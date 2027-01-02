//! The nshs garbage-collected heap (design doc section 4).
//!
//! Layout, following Go's runtime:
//!
//! * Memory comes in **arenas** of [`ARENA_SIZE`] bytes, aligned to their size.
//!   The first page of an arena holds an [`ArenaHeader`] that maps each page to
//!   the span that owns it, so the span of any object is found with a mask and
//!   two loads.
//! * A **span** is a run of [`PAGE_SIZE`] pages holding objects of a single
//!   size class, or one large object. Spans are either *scan* (their objects
//!   may contain pointers) or *noscan* (the collector never looks inside them).
//! * Allocation and mark bits live in per-span side bitmaps, not in object
//!   headers.
//!
//! * Small objects are allocated by bumping a pointer through a **run**:
//!   consecutive free slots of the current span, claimed at once (their
//!   allocation bits set). Generated code allocates inline from the same runs
//!   ([`Heap::runs_ptr`]). Slots of a run that are still unused when a
//!   collection starts are unmarked, so the sweep frees them.
//!
//! This version collects with a stop-the-world mark and sweep. The caller
//! decides when collecting is safe (at a safepoint, when every live
//! pointer is visible to the root callback).

mod size_class;

use std::{alloc::Layout, ptr::NonNull};

pub use size_class::{class_of, CLASS_SIZES, MAX_SMALL};

/// `log2` of [`PAGE_SIZE`].
pub const PAGE_SHIFT: u32 = 12;
/// Small, as most programs have a few objects of each of many sizes: what a
/// page does not hold is wasted.
pub const PAGE_SIZE: usize = 1 << PAGE_SHIFT;
pub const ARENA_SIZE: usize = 512 << 10;
const PAGES_PER_ARENA: usize = ARENA_SIZE / PAGE_SIZE;
const NO_SPAN: u32 = u32::MAX;

/// Header at the start of every object.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjHeader {
    /// Index into the heap's type table.
    pub type_id: u32,
    /// Per-type data: the length of strings and arrays, ...
    pub aux: u32,
}

pub const HEADER_SIZE: usize = std::mem::size_of::<ObjHeader>();

/// Identifies an object type registered with [`Heap::register_type`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(pub u32);

/// How the collector finds the pointers inside objects of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trace {
    /// No pointers (strings, numeric arrays): allocated in noscan spans.
    Leaf,
    /// Full 64-bit pointers at fixed byte offsets from the object start.
    Fields(Box<[u32]>),
    /// `aux` full 64-bit pointer slots starting at byte offset `start`.
    Slots { start: u32 },
}

/// The registered types. A program has tens of thousands, most of them traced
/// like many others.
#[derive(Default)]
struct Types {
    /// By type, its [`Trace`]: 0 for no pointers, `start << 1 | 1` for slots,
    /// or `at << 1` for fields at the offsets that start at `offsets[at]`.
    traces: Vec<u32>,
    /// Lists of offsets, each after its length (and one item that is of
    /// none).
    offsets: Vec<u32>,
    /// Finalizers, by type (none for those it is too short for).
    finalizers: Vec<Option<Finalizer>>,
}

/// A [`Trace`] of [`Types`].
enum Pointers<'a> {
    None,
    Fields(&'a [u32]),
    Slots(usize),
}

impl Types {
    fn len(&self) -> u32 {
        self.traces.len() as u32
    }

    /// The trace of fields at `offsets`, for `traces`.
    fn fields(&mut self, offsets: &[u32]) -> u32 {
        if offsets.is_empty() {
            return 0;
        }
        if self.offsets.is_empty() {
            self.offsets.push(0);
        }
        let at = self.offsets.len() as u32;
        self.offsets.push(offsets.len() as u32);
        self.offsets.extend_from_slice(offsets);
        at << 1
    }

    fn truncate(&mut self, n: u32) {
        let forgotten = self.traces.drain(n as usize..);
        // (Types have the offsets registered with them.)
        let fields = forgotten.filter(|t| *t != 0 && t & 1 == 0);
        if let Some(first) = fields.min() {
            self.offsets.truncate((first >> 1) as usize);
        }
        self.finalizers.truncate(n as usize);
    }

    fn is_leaf(&self, ty: u32) -> bool {
        self.traces[ty as usize] == 0
    }

    fn finalizer(&self, ty: u32) -> Option<Finalizer> {
        self.finalizers.get(ty as usize).copied().flatten()
    }

    /// # Safety
    ///
    /// `ty` must be registered.
    #[inline(always)]
    unsafe fn pointers(&self, ty: u32) -> Pointers<'_> {
        // SAFETY: guaranteed by the caller, and by how `traces` are made.
        unsafe {
            match *self.traces.get_unchecked(ty as usize) {
                0 => Pointers::None,
                slots if slots & 1 == 1 => Pointers::Slots((slots >> 1) as usize),
                fields => {
                    let at = (fields >> 1) as usize;
                    let len = *self.offsets.get_unchecked(at) as usize;
                    Pointers::Fields(self.offsets.get_unchecked(at + 1..at + 1 + len))
                }
            }
        }
    }
}

/// Free slots of one size class being allocated by bumping `next` up to
/// `end` (both 0 when there is no run).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Run {
    pub next: usize,
    pub end: usize,
}

/// Objects of this size class (over 128 bytes) and larger ones are few in
/// most programs: those without pointers share the (scan) spans of those
/// with some, rather than have pages of their own.
const FIRST_SHARED: usize = 9;

/// Whether an object of size class `class` goes to a scan span, `scan` when
/// it has pointers.
fn in_scan_span(class: usize, scan: bool) -> bool {
    scan || class >= FIRST_SHARED
}

/// Index of the run for objects of size class `class` in [`Heap::runs_ptr`]
/// (`scan`: with pointers).
pub fn run_index(class: usize, scan: bool) -> usize {
    let scan = in_scan_span(class, scan);
    scan as usize * CLASS_SIZES.len() + class
}

/// Byte offset of [`ArenaHeader::dirty_page`] from the arena base address.
pub const ARENA_DIRTY_OFFSET: usize = PAGES_PER_ARENA * 4;

/// Metadata in the first page of every arena.
#[repr(C)]
struct ArenaHeader {
    /// Span index owning each page, or [`NO_SPAN`].
    page_span: [u32; PAGES_PER_ARENA],
    /// Non-zero when a reference was stored into an object on page `p` since
    /// the last GC (remembered set for generational sticky-mark minor GC).
    dirty_page: [u8; PAGES_PER_ARENA],
}

const _: () = assert!(std::mem::offset_of!(ArenaHeader, dirty_page) == ARENA_DIRTY_OFFSET);

struct Arena {
    base: NonNull<u8>,
    layout: Layout,
    /// Bit `i` set: page `i` is free. Page 0 holds the header. Unused for
    /// huge arenas.
    free_pages: u128,
    /// Bit `i` set: page `i` was already free at the end of the previous GC
    /// cycle (used to avoid scavenging hot churn pages every cycle).
    idle_free_pages: u128,
    /// Bit `i` set: free page `i` has already been advised unused to the OS.
    scavenged_pages: u128,
    huge: bool,
}

impl Arena {
    /// The pages of `mask`, consecutive ones, are used again.
    fn reuse(&mut self, mask: u128) {
        if self.scavenged_pages & mask != 0 {
            self.scavenged_pages &= !mask;
            let first = mask.trailing_zeros() as usize;
            // SAFETY: pages of the arena.
            let at = unsafe { self.base.as_ptr().add(first * PAGE_SIZE) };
            crate::mem::used(at, mask.count_ones() as usize * PAGE_SIZE);
        }
    }

    /// Lets the system take those of the free pages of `mask` that come at
    /// least `min` together. (With those next to them it was offered before:
    /// its own pages may be larger, and it takes whole ones only.)
    fn scavenge(&mut self, mask: u128, min: usize) {
        let mut rest = mask & self.free_pages;
        while rest != 0 {
            let start = rest.trailing_zeros() as usize;
            let len = (!(rest >> start)).trailing_zeros() as usize;
            // (Page 0 is never free.)
            let run = ((1u128 << len) - 1) << start;
            rest &= !run;
            if len >= min && run & !self.scavenged_pages != 0 {
                // SAFETY: pages of the arena, which are free.
                let at = unsafe { self.base.as_ptr().add(start * PAGE_SIZE) };
                crate::mem::unused(at, len * PAGE_SIZE);
                self.scavenged_pages |= run;
            }
        }
    }
}

/// A partially-scanned large pointer-slot array (`Slots`).
struct ArrayChunk {
    obj: NonNull<ObjHeader>,
    next: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanKind {
    Free,
    Small,
    Large,
}

/// Maximum bitmap words per span (4: 256 slots).
const MAX_SPAN_WORDS: usize = PAGE_SIZE / 16 / 64;

/// Computes the 24-bit fixed-point reciprocal of `obj_size / 8` so slot index
/// is `((addr - base) >> 3) * magic >> 24` without hardware division.
#[inline]
fn span_div_magic(obj_size: u32) -> u32 {
    debug_assert!(obj_size >= 16 && obj_size.is_multiple_of(8));
    let s = obj_size >> 3;
    (1u32 << 24).div_ceil(s)
}

#[repr(C, align(64))]
struct Span {
    /// Start address of the span (`arena.base + first_page * PAGE_SIZE`).
    base: usize,
    /// Fixed-point reciprocal for `locate()`, or 0 for large/free spans.
    div_magic: u32,
    /// Bytes counted toward `marked_bytes` (`obj_size` for small, `n_pages *
    /// PAGE_SIZE` for large), with `scan` packed in bit 0 (sizes are multiples
    /// of 8). Kept together with `base`, `div_magic`, and `mark[0..6]` in the
    /// first 64-byte cache line for single-line marking.
    obj_bytes_scan: u32,
    mark: [u64; MAX_SPAN_WORDS],
    // Allocator / sweeper metadata (not touched during marking).
    alloc: [u64; MAX_SPAN_WORDS],
    kind: SpanKind,
    class: u8,
    words: u8,
    scan: bool,
    /// Whether this span has received young allocations since the last GC.
    has_young: bool,
    obj_size: u32,
    n_objs: u32,
    /// Next slot to look at when allocating.
    cursor: u32,
    live: u32,
    arena: u32,
    first_page: u32,
    n_pages: u32,
}

impl Span {
    #[inline(always)]
    fn base_ptr(&self) -> *mut u8 {
        self.base as *mut u8
    }

    #[inline(always)]
    fn is_full(&self) -> bool {
        self.live == self.n_objs
    }
}

/// Collector statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Bytes in allocated slots right now.
    pub bytes_in_use: usize,
    /// Bytes that survived the last collection.
    pub live_after_last_gc: usize,
    pub collections: u64,
    /// Collections done incrementally (see [`Heap::step`]).
    pub incremental_collections: u64,
    pub arenas: usize,
    /// Bytes of memory obtained from the system for arenas.
    pub arena_bytes: usize,
    /// Pauses: each time the collector worked while the program waited
    /// (starting, stepping or finishing a cycle, or a full collection).
    pub pauses: u64,
    pub pause_total_ns: u64,
    pub pause_max_ns: u64,
    /// Pauses by duration: bucket `i` counts those shorter than `2^i` µs;
    /// the last bucket the longer ones.
    pub pause_buckets: [u64; PAUSE_BUCKETS],
}

/// Number of [`Stats::pause_buckets`].
pub const PAUSE_BUCKETS: usize = 16;

impl Stats {
    /// An upper bound of the `q`-quantile (0..=1) of the pause durations,
    /// in microseconds (from the buckets); 0 without pauses.
    pub fn pause_quantile_us(&self, q: f64) -> u64 {
        let total: u64 = self.pause_buckets.iter().sum();
        if total == 0 {
            return 0;
        }
        let want = (total as f64 * q).ceil().max(1.0) as u64;
        let mut seen = 0;
        for (i, n) in self.pause_buckets.iter().enumerate() {
            seen += n;
            if seen >= want {
                return 1 << i;
            }
        }
        1 << (PAUSE_BUCKETS - 1)
    }
}

/// Live object count and byte footprint for one GC [`TypeId`] (from
/// [`Heap::dump_by_type`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeUsage {
    pub type_id: TypeId,
    pub count: u64,
    pub bytes: usize,
}

/// Tuning knobs (design doc 4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Collect when the heap grows by this percentage over the live data
    /// of the last collection.
    pub gc_percent: u32,
    /// Never collect below this heap size.
    pub min_heap: usize,
    /// The same for the first collection, when that is more: what a program
    /// makes while it starts is mostly there to stay, and looking through
    /// it finds little.
    pub start_heap: usize,
    /// While a program fills a heap of `min_heap` again in no time, the
    /// size grows, up to this one: many collections of little each take
    /// longer than they are worth. For a small `min_heap`; nothing where it
    /// is no larger.
    pub burst_heap: usize,
    /// Mark incrementally (design doc 4.5, v2): marking is spread over
    /// the allocation slow paths, with a write barrier; only the start
    /// and the end of a cycle stop the program.
    pub incremental: bool,
    /// Soft limit of the heap size in bytes (0: none): collections start
    /// earlier as the heap approaches it (design doc 4.6).
    pub memory_limit: usize,
    /// Verification mode (design doc 4.10): after every minor or incremental
    /// collection, re-marks from roots into a fresh bitmap and panics if any
    /// reachable object was missed by write barriers or sticky-mark tracking.
    pub verify: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gc_percent: 100,
            min_heap: 4 << 20,
            start_heap: 0,
            burst_heap: 4 << 20,
            incremental: true,
            memory_limit: 0,
            verify: false,
        }
    }
}

/// Collections that come faster than this are those of a program that
/// allocates a lot ([`Config::burst_heap`]).
const BURST_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Base work units per incremental step (one step per allocation slow
/// path, which hands out up to 64 objects). Smaller steps cost
/// throughput (binary_trees: 256 is 7% slower than stop-the-world, 4096
/// the same); a step of 4096 units stays far below the pause target.
const MARK_BUDGET: usize = 4096;

/// Upper cap for dynamically paced incremental steps under bursty allocation,
/// keeping single-step latency bounded while avoiding emergency `finish()` STW.
const MAX_MARK_BUDGET: usize = 16384;

/// Maximum pointer slots scanned from a single large reference array in one
/// chunk before yielding back to the work budget.
const ARRAY_CHUNK_SLOTS: usize = 1024;

/// Number of array pointer slots counted as 1 mark work unit.
const SLOTS_PER_WORK: usize = 8;

/// How many bytes [`Heap::idle_step`] marks at a time.
const IDLE_WORK: usize = 256 << 10;

/// Minimum contiguous free pages (16 * 4 KiB = 64 KiB) in a retained arena to
/// advise unused to the OS while the program runs ([`Heap::trim`] gives all
/// back).
const MIN_SCAVENGE_PAGES: usize = 16;

/// Unswept spans swept at each run refill (besides those swept to find
/// space), so that sweeping finishes long before the next cycle.
const SWEEP_PER_REFILL: usize = 2;

/// A garbage-collected heap.
pub struct Heap {
    arenas: Vec<Arena>,
    spans: Vec<Span>,
    free_span_slots: Vec<u32>,
    /// Current allocation span per `[scan as usize][class]`.
    current: [Vec<u32>; 2],
    /// Spans with free slots per `[scan as usize][class]`.
    partial: [Vec<Vec<u32>>; 2],
    /// The current run per [`run_index`].
    runs: Box<[Run]>,
    types: Types,
    /// Live objects of types with finalizers.
    finalizable: Vec<NonNull<ObjHeader>>,
    /// Live `WeakRef` cells (16B: header + weak target at offset 8).
    weak_cells: Vec<NonNull<ObjHeader>>,
    /// Live `WeakMap` ephemeron entries (24B: header + weak key at 8 + value at
    /// 16).
    ephemerons: Vec<NonNull<ObjHeader>>,
    stats: Stats,
    config: Config,
    threshold: usize,
    /// [`Config::min_heap`], or more while the program allocates a lot.
    min_heap: usize,
    /// When the last collection ended.
    collected: Option<std::time::Instant>,
    mark_stack: Vec<NonNull<ObjHeader>>,
    /// Partially-scanned large pointer-slot arrays (chunked incremental
    /// marking).
    mark_chunks: Vec<ArrayChunk>,
    /// An incremental marking cycle is in progress: stores of references
    /// into heap objects must call [`Heap::shade`].
    marking: bool,
    /// Bytes of the objects marked in the current cycle.
    marked_bytes: usize,
    /// Heap `bytes_in_use` when the current incremental cycle started (pacer).
    mark_start_bytes: usize,
    /// Heap `bytes_in_use` at the previous incremental step (pacer).
    mark_last_bytes: usize,
    /// Spans not swept since the last cycle (lazy sweeping): they are
    /// swept when the allocator needs space, a few at each refill, and all
    /// before the next cycle starts.
    unswept: Vec<u32>,
    /// Surviving bytes currently marked (`mark == 1`, old generation).
    old_bytes: usize,
    /// `old_bytes` threshold that triggers a full (major) GC instead of a
    /// sticky-mark minor GC.
    major_threshold: usize,
    /// See [`Heap::collect_soon`].
    soon: bool,
    /// Spans that received allocations since the last GC (the only spans that
    /// can hold unmarked young objects and need sweeping after a minor GC).
    young_spans: Vec<u32>,
}

/// Runs when an object of a type registered with
/// [`Heap::register_finalized_type`] is collected (or the heap is dropped).
/// It must not touch other objects of the heap, which may be gone already.
pub type Finalizer = unsafe fn(NonNull<ObjHeader>);

// SAFETY: the heap owns all memory it points to; it is moved between
// threads as a whole, never shared.
unsafe impl Send for Heap {}

impl Default for Heap {
    fn default() -> Self {
        Self::new(Config::default())
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        for obj in std::mem::take(&mut self.finalizable) {
            // SAFETY: the object is still allocated.
            let ty = unsafe { (*obj.as_ptr()).type_id };
            if let Some(f) = self.types.finalizer(ty) {
                // SAFETY: the finalizer belongs to the object's type.
                unsafe { f(obj) };
            }
        }
        for arena in self.arenas.drain(..) {
            // SAFETY: allocated in `new_arena` with this layout.
            unsafe { crate::mem::free(arena.base, arena.layout) };
        }
    }
}

impl Heap {
    pub fn new(config: Config) -> Self {
        let n = CLASS_SIZES.len();
        Self {
            arenas: Vec::new(),
            spans: Vec::new(),
            free_span_slots: Vec::new(),
            current: [vec![NO_SPAN; n], vec![NO_SPAN; n]],
            partial: [vec![Vec::new(); n], vec![Vec::new(); n]],
            runs: vec![Run::default(); 2 * n].into_boxed_slice(),
            types: Types::default(),
            finalizable: Vec::new(),
            weak_cells: Vec::new(),
            ephemerons: Vec::new(),
            stats: Stats::default(),
            config,
            threshold: config.min_heap.max(config.start_heap),
            min_heap: config.min_heap,
            collected: None,
            mark_stack: Vec::new(),
            mark_chunks: Vec::new(),
            marking: false,
            marked_bytes: 0,
            mark_start_bytes: 0,
            mark_last_bytes: 0,
            unswept: Vec::new(),
            old_bytes: 0,
            major_threshold: (config.min_heap.max(config.start_heap)).saturating_mul(2),
            soon: false,
            young_spans: Vec::new(),
        }
    }

    pub fn register_type(&mut self, trace: Trace) -> TypeId {
        let trace = match trace {
            Trace::Leaf => 0,
            Trace::Fields(offsets) => self.types.fields(&offsets),
            Trace::Slots { start } => start << 1 | 1,
        };
        self.types.traces.push(trace);
        TypeId(self.types.len() - 1)
    }

    /// Registers types of which the fields that are pointers are given as
    /// `layouts` (their byte offsets from the object start), one for each of
    /// `types`: the number of its layout. Returns the first (the others
    /// follow).
    pub fn register_types<'a>(
        &mut self,
        layouts: impl IntoIterator<Item = &'a [u32]>,
        types: &[u32],
    ) -> TypeId {
        let first = self.types.len();
        let traces: Vec<u32> = (layouts.into_iter())
            .map(|offsets| self.types.fields(offsets))
            .collect();
        let of = types.iter().map(|layout| traces[*layout as usize]);
        self.types.traces.extend(of);
        TypeId(first)
    }

    /// Registers a type whose objects run `finalizer` when they are
    /// collected or when the heap is dropped.
    pub fn register_finalized_type(&mut self, trace: Trace, finalizer: Finalizer) -> TypeId {
        let ty = self.register_type(trace);
        self.types.finalizers.resize(ty.0 as usize + 1, None);
        self.types.finalizers[ty.0 as usize] = Some(finalizer);
        ty
    }

    /// Number of registered types.
    pub fn n_types(&self) -> u32 {
        self.types.len()
    }

    /// Whether objects of type `ty` have no pointers.
    pub fn is_leaf(&self, ty: TypeId) -> bool {
        self.types.is_leaf(ty.0)
    }

    /// Forgets the types from number `n` on, whose objects get others next
    /// ([`Heap::for_each_live`]). They must have no finalizers.
    pub fn forget_types(&mut self, n: u32) {
        self.types.truncate(n);
    }

    /// Calls `f` with the header of every object left by the collection
    /// ([`Heap::collect`]) just done. A header changed to another type must
    /// be one traced in the same way.
    pub fn for_each_live(&mut self, mut f: impl FnMut(NonNull<ObjHeader>)) {
        self.finish_sweep();
        self.each_allocated(|addr, _| {
            f(NonNull::new(addr as *mut ObjHeader).expect("an object"));
        });
    }

    /// Calls `f` with the address and the bytes of every allocated object.
    fn each_allocated(&self, mut f: impl FnMut(usize, usize)) {
        for span in &self.spans {
            match span.kind {
                SpanKind::Free => {}
                SpanKind::Small => {
                    let run = self.runs[run_index(span.class as usize, span.scan)];
                    let size = span.obj_size as usize;
                    for (w, &bits) in span.alloc.iter().enumerate().take(span.words as usize) {
                        let mut bits = bits;
                        while bits != 0 {
                            let bit = bits.trailing_zeros() as usize;
                            bits &= bits - 1;
                            let addr = span.base + (w * 64 + bit) * size;
                            // (The unused tail of the active run holds none.)
                            if !(run.next..run.end).contains(&addr) {
                                f(addr, size);
                            }
                        }
                    }
                }
                SpanKind::Large => f(span.base, span.n_pages as usize * PAGE_SIZE),
            }
        }
    }

    pub fn stats(&self) -> Stats {
        Stats {
            bytes_in_use: self.stats.bytes_in_use - self.unused_run_bytes(),
            ..self.stats
        }
    }

    /// Walks all currently allocated objects across every active span and
    /// aggregates live object counts and byte footprints by [`TypeId`].
    pub fn dump_by_type(&self) -> Vec<TypeUsage> {
        let mut counts = vec![0u64; self.types.len() as usize];
        let mut bytes = vec![0usize; self.types.len() as usize];
        self.each_allocated(|addr, size| {
            // SAFETY: an allocated object has an initialized header.
            let tid = unsafe { (*(addr as *const ObjHeader)).type_id } as usize;
            if tid < counts.len() {
                counts[tid] += 1;
                bytes[tid] += size;
            }
        });
        let mut out = Vec::new();
        for (i, (&count, &b)) in counts.iter().zip(&bytes).enumerate() {
            if count > 0 {
                out.push(TypeUsage {
                    type_id: TypeId(i as u32),
                    count,
                    bytes: b,
                });
            }
        }
        out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| b.count.cmp(&a.count)));
        out
    }

    /// Allocates a 16-byte weak reference cell (`header` + weak `target` at
    /// offset 8). `ty` must be registered with [`Trace::Leaf`].
    pub fn alloc_weak(&mut self, ty: TypeId, target: u64) -> NonNull<ObjHeader> {
        debug_assert!(self.types.is_leaf(ty.0));
        let obj = self.alloc(ty, HEADER_SIZE + 8, 0);
        // SAFETY: `obj` has 8 bytes after the header.
        unsafe { (obj.as_ptr().cast::<u8>().add(HEADER_SIZE) as *mut u64).write(target) };
        self.weak_cells.push(obj);
        obj
    }

    /// Allocates a 24-byte ephemeron entry (`header` + weak `key` at offset 8
    /// + `value` at offset 16). `ty` must be registered with [`Trace::Leaf`].
    pub fn alloc_ephemeron(&mut self, ty: TypeId, key: u64, value: u64) -> NonNull<ObjHeader> {
        debug_assert!(self.types.is_leaf(ty.0));
        let obj = self.alloc(ty, HEADER_SIZE + 16, 0);
        // SAFETY: `obj` has 16 bytes after the header.
        unsafe {
            let body = obj.as_ptr().cast::<u8>().add(HEADER_SIZE);
            (body as *mut u64).write(key);
            (body.add(8) as *mut u64).write(value);
        }
        self.ephemerons.push(obj);
        obj
    }

    /// Bytes of the runs not allocated yet (counted as in use when the
    /// runs were claimed).
    fn unused_run_bytes(&self) -> usize {
        self.runs.iter().map(|r| r.end - r.next).sum()
    }

    /// The runs, indexed by [`run_index`]. Code that allocates from them
    /// must zero the slot and write the header; it must not allocate
    /// objects of types with finalizers. The array does not move.
    pub fn runs_ptr(&mut self) -> *mut Run {
        self.runs.as_mut_ptr()
    }

    /// Whether the heap has grown enough that the caller should collect at
    /// its next safepoint.
    pub fn should_collect(&self) -> bool {
        // While marking, every safepoint does a step of marking.
        if self.marking {
            return true;
        }
        // Claimed bytes bound the bytes in use from above.
        self.stats.bytes_in_use >= self.threshold
            && self.stats.bytes_in_use - self.unused_run_bytes() >= self.threshold
    }

    /// Allocates a zeroed object of `size` bytes (header included).
    pub fn alloc(&mut self, ty: TypeId, size: usize, aux: u32) -> NonNull<ObjHeader> {
        assert!(size >= HEADER_SIZE);
        let scan = !self.types.is_leaf(ty.0);
        let ptr = match class_of(size) {
            Some(class) => self.alloc_small(class, scan),
            None => {
                let (ptr, slot) = self.alloc_large(size, scan);
                self.stats.bytes_in_use += slot;
                ptr
            }
        };
        // SAFETY: `ptr` points to `slot >= size` writable bytes.
        unsafe {
            std::ptr::write_bytes(ptr.as_ptr(), 0, size);
            let header = ptr.as_ptr() as *mut ObjHeader;
            header.write(ObjHeader { type_id: ty.0, aux });
            let obj = NonNull::new_unchecked(header);
            if self.types.finalizer(ty.0).is_some() {
                self.finalizable.push(obj);
            }
            obj
        }
    }

    /// Allocates an uninitialized leaf (noscan, non-finalized) object of `size`
    /// bytes with its header initialized. The caller must initialize every byte
    /// it reads after the header.
    #[inline]
    pub fn alloc_leaf_uninit(&mut self, ty: TypeId, size: usize, aux: u32) -> NonNull<ObjHeader> {
        debug_assert!(size >= HEADER_SIZE);
        debug_assert!(self.types.is_leaf(ty.0));
        debug_assert!(self.types.finalizer(ty.0).is_none());
        let ptr = match class_of(size) {
            Some(class) => self.alloc_small(class, false),
            None => {
                let (ptr, slot) = self.alloc_large(size, false);
                self.stats.bytes_in_use += slot;
                ptr
            }
        };
        // SAFETY: `ptr` points to `slot >= size` writable bytes.
        unsafe {
            let header = ptr.as_ptr() as *mut ObjHeader;
            header.write(ObjHeader { type_id: ty.0, aux });
            NonNull::new_unchecked(header)
        }
    }

    /// Allocates an uninitialized traced (non-finalized) object of `size` bytes
    /// with its header initialized.
    ///
    /// # Safety
    ///
    /// The caller must initialize every traced reference field/slot before the
    /// next garbage collection safepoint.
    #[inline]
    pub unsafe fn alloc_scan_uninit(
        &mut self,
        ty: TypeId,
        size: usize,
        aux: u32,
    ) -> NonNull<ObjHeader> {
        debug_assert!(size >= HEADER_SIZE);
        debug_assert!(self.types.finalizer(ty.0).is_none());
        let scan = !self.types.is_leaf(ty.0);
        let ptr = match class_of(size) {
            Some(class) => self.alloc_small(class, scan),
            None => {
                let (ptr, slot) = self.alloc_large(size, scan);
                self.stats.bytes_in_use += slot;
                ptr
            }
        };
        // SAFETY: `ptr` points to `slot >= size` writable bytes.
        unsafe {
            let header = ptr.as_ptr() as *mut ObjHeader;
            header.write(ObjHeader { type_id: ty.0, aux });
            NonNull::new_unchecked(header)
        }
    }

    fn alloc_small(&mut self, class: usize, scan: bool) -> NonNull<u8> {
        let scan = in_scan_span(class, scan);
        let size = CLASS_SIZES[class] as usize;
        let run = &mut self.runs[run_index(class, scan)];
        if run.end - run.next < size {
            self.refill(class, scan);
        }
        let run = &mut self.runs[run_index(class, scan)];
        let p = run.next;
        run.next += size;
        // SAFETY: runs lie inside spans.
        unsafe { NonNull::new_unchecked(p as *mut u8) }
    }

    /// Claims a new run for a size class (the old one is used up).
    fn refill(&mut self, class: usize, scan: bool) {
        let s = scan as usize;
        loop {
            let span_id = self.current[s][class];
            if span_id != NO_SPAN {
                if let Some(run) = self.take_run(span_id) {
                    // Lazy sweeping makes progress with allocation.
                    for _ in 0..SWEEP_PER_REFILL {
                        let Some(id) = self.unswept.pop() else { break };
                        self.sweep_span(id);
                    }
                    self.runs[run_index(class, scan)] = run;
                    return;
                }
            }
            let next = match self.partial[s][class].pop() {
                Some(id) => id,
                None => match self.sweep_for(class, scan) {
                    Some(id) => id,
                    None => self.new_small_span(class, scan),
                },
            };
            self.current[s][class] = next;
        }
    }

    /// Claims the next consecutive free slots of a span (extending across
    /// adjacent free bitmap words to amortize refill calls).
    fn take_run(&mut self, span_id: u32) -> Option<Run> {
        let span = &mut self.spans[span_id as usize];
        if span.is_full() {
            return None;
        }
        let words = span.words as usize;
        let mut w = (span.cursor / 64) as usize;
        for _ in 0..=words {
            if w >= words {
                w = 0;
            }
            let free = !span.alloc[w];
            if free != 0 {
                let bit = free.trailing_zeros();
                let index = w as u32 * 64 + bit;
                if index < span.n_objs {
                    let mut count = ((free >> bit).trailing_ones()).min(span.n_objs - index);
                    let mask = if count == 64 {
                        u64::MAX
                    } else {
                        ((1u64 << count) - 1) << bit
                    };
                    span.alloc[w] |= mask;
                    // Extend into following bitmap words when the run reached
                    // bit 63 of word `w`.
                    if bit + count == 64 {
                        let mut nw = w + 1;
                        while nw < words && index + count < span.n_objs {
                            let rem = span.n_objs - (index + count);
                            let nfree = !span.alloc[nw];
                            let run_bits = nfree.trailing_ones().min(rem);
                            if run_bits == 0 {
                                break;
                            }
                            let nmask = if run_bits == 64 {
                                u64::MAX
                            } else {
                                (1u64 << run_bits) - 1
                            };
                            span.alloc[nw] |= nmask;
                            count += run_bits;
                            if run_bits < 64 {
                                break;
                            }
                            nw += 1;
                        }
                    }
                    span.live += count;
                    span.cursor = index + count;
                    let size = span.obj_size as usize;
                    let base = span.base;
                    if !span.has_young {
                        span.has_young = true;
                        self.young_spans.push(span_id);
                    }
                    self.stats.bytes_in_use += count as usize * size;
                    let next = base + index as usize * size;
                    return Some(Run {
                        next,
                        end: next + count as usize * size,
                    });
                }
            }
            w += 1;
        }
        None
    }

    fn new_span_slot(&mut self) -> u32 {
        if let Some(id) = self.free_span_slots.pop() {
            return id;
        }
        self.spans.push(Span {
            base: 0,
            div_magic: 0,
            obj_bytes_scan: 0,
            mark: [0; MAX_SPAN_WORDS],
            alloc: [0; MAX_SPAN_WORDS],
            kind: SpanKind::Free,
            class: 0,
            words: 0,
            scan: false,
            has_young: false,
            obj_size: 0,
            n_objs: 0,
            cursor: 0,
            live: 0,
            arena: 0,
            first_page: 0,
            n_pages: 0,
        });
        self.spans.len() as u32 - 1
    }

    fn new_small_span(&mut self, class: usize, scan: bool) -> u32 {
        let obj_size = CLASS_SIZES[class] as usize;
        // (Large ones are few.)
        let n_pages = (obj_size * 4).div_ceil(PAGE_SIZE);
        let n_objs = (n_pages * PAGE_SIZE / obj_size) as u32;
        let (arena, first_page) = self.alloc_pages(n_pages);
        let id = self.new_span_slot();
        let words = (n_objs as usize).div_ceil(64);
        debug_assert!(words <= MAX_SPAN_WORDS);
        let base =
            self.arenas[arena as usize].base.as_ptr() as usize + first_page as usize * PAGE_SIZE;
        self.spans[id as usize] = Span {
            base,
            div_magic: span_div_magic(obj_size as u32),
            obj_bytes_scan: (obj_size as u32) | (scan as u32),
            mark: [0; MAX_SPAN_WORDS],
            alloc: [0; MAX_SPAN_WORDS],
            kind: SpanKind::Small,
            class: class as u8,
            words: words as u8,
            scan,
            has_young: false,
            obj_size: obj_size as u32,
            n_objs,
            cursor: 0,
            live: 0,
            arena,
            first_page,
            n_pages: n_pages as u32,
        };
        self.set_page_owner(arena, first_page, n_pages, id);
        id
    }

    fn alloc_large(&mut self, size: usize, scan: bool) -> (NonNull<u8>, usize) {
        let n_pages = size.div_ceil(PAGE_SIZE);
        let (arena, first_page) = if n_pages < PAGES_PER_ARENA {
            self.alloc_pages(n_pages)
        } else {
            (self.new_arena(PAGE_SIZE + n_pages * PAGE_SIZE, true), 1)
        };
        let id = self.new_span_slot();
        let base =
            self.arenas[arena as usize].base.as_ptr() as usize + first_page as usize * PAGE_SIZE;
        let mut alloc = [0; MAX_SPAN_WORDS];
        alloc[0] = 1;
        self.spans[id as usize] = Span {
            base,
            div_magic: 0,
            obj_bytes_scan: ((n_pages * PAGE_SIZE) as u32) | (scan as u32),
            mark: [0; MAX_SPAN_WORDS],
            alloc,
            kind: SpanKind::Large,
            class: 0,
            words: 1,
            scan,
            has_young: true,
            obj_size: size as u32,
            n_objs: 1,
            cursor: 0,
            live: 1,
            arena,
            first_page,
            n_pages: n_pages as u32,
        };
        self.young_spans.push(id);
        self.set_page_owner(arena, first_page, n_pages.min(PAGES_PER_ARENA - 1), id);
        let p = self.spans[id as usize].base_ptr();
        (NonNull::new(p).expect("arena memory"), n_pages * PAGE_SIZE)
    }

    fn header_of(&self, arena: u32) -> *mut ArenaHeader {
        self.arenas[arena as usize].base.as_ptr() as *mut ArenaHeader
    }

    fn set_page_owner(&mut self, arena: u32, first: u32, n: usize, span: u32) {
        let header = self.header_of(arena);
        for p in first as usize..first as usize + n {
            // SAFETY: the header occupies the first page of the arena.
            unsafe { (*header).page_span[p] = span };
        }
    }

    /// Finds `n` contiguous free pages (`n < PAGES_PER_ARENA`).
    fn alloc_pages(&mut self, n: usize) -> (u32, u32) {
        let mask: u128 = if n == 128 { !0 } else { (1u128 << n) - 1 };
        loop {
            for (i, arena) in self.arenas.iter_mut().enumerate() {
                if arena.huge || arena.free_pages == 0 {
                    continue;
                }
                if n == 1 {
                    let p = arena.free_pages.trailing_zeros() as usize;
                    if p < PAGES_PER_ARENA {
                        let bit = 1u128 << p;
                        arena.free_pages &= !bit;
                        arena.idle_free_pages &= !bit;
                        arena.reuse(bit);
                        return (i as u32, p as u32);
                    }
                    continue;
                }
                let mut start = (arena.free_pages.trailing_zeros() as usize).max(1);
                while start + n <= PAGES_PER_ARENA {
                    let want = mask << start;
                    if arena.free_pages & want == want {
                        arena.free_pages &= !want;
                        arena.idle_free_pages &= !want;
                        arena.reuse(want);
                        return (i as u32, start as u32);
                    }
                    start += 1;
                }
            }
            // Unswept spans may free pages.
            if self.unswept.is_empty() {
                break;
            }
            self.finish_sweep();
        }
        let i = self.new_arena(ARENA_SIZE, false);
        let want = mask << 1;
        self.arenas[i as usize].free_pages &= !want;
        (i, 1)
    }

    fn new_arena(&mut self, size: usize, huge: bool) -> u32 {
        let size = size.div_ceil(ARENA_SIZE) * ARENA_SIZE;
        let layout = Layout::from_size_align(size, ARENA_SIZE).expect("arena layout");
        let base = crate::mem::alloc(layout);
        // SAFETY: the first page is ours; initialize the header.
        unsafe {
            (base.as_ptr() as *mut ArenaHeader).write(ArenaHeader {
                page_span: [NO_SPAN; PAGES_PER_ARENA],
                dirty_page: [0; PAGES_PER_ARENA],
            })
        };
        self.arenas.push(Arena {
            base,
            layout,
            free_pages: if huge { 0 } else { !1u128 },
            idle_free_pages: 0,
            scavenged_pages: 0,
            huge,
        });
        self.stats.arenas = self.arenas.len();
        self.stats.arena_bytes += size;
        self.arenas.len() as u32 - 1
    }

    /// Finds the span and slot index of an object without division.
    #[inline(always)]
    fn locate(&self, obj: NonNull<ObjHeader>) -> (u32, u32) {
        let addr = obj.as_ptr() as usize;
        let base = addr & !(ARENA_SIZE - 1);
        let page = (addr - base) >> PAGE_SHIFT;
        // SAFETY: every object lies in an arena whose first page holds a
        // header. Objects of huge arenas start at page 1.
        let span_id = unsafe { (*(base as *const ArenaHeader)).page_span[page] };
        // SAFETY: `span_id` came from a live object's arena page table.
        let span = unsafe { self.spans.get_unchecked(span_id as usize) };
        let index = if span.div_magic != 0 {
            let delta8 = ((addr - span.base) >> 3) as u64;
            let idx = ((delta8 * span.div_magic as u64) >> 24) as u32;
            debug_assert_eq!(idx, ((addr - span.base) / span.obj_size as usize) as u32);
            idx
        } else {
            0
        };
        (span_id, index)
    }

    /// How many collections there have been: while it stays the same, no
    /// object is freed.
    #[inline]
    pub fn collections(&self) -> u64 {
        self.stats.collections
    }

    /// Whether an incremental marking cycle is in progress (stores of
    /// references into heap objects must then call [`Heap::shade`]).
    pub fn is_marking(&self) -> bool {
        self.marking
    }

    /// The write barrier (an insertion barrier, Dijkstra): `raw`, a
    /// reference just stored into a heap object, is marked so that it is
    /// scanned in this cycle. Does nothing when not marking.
    ///
    /// # Safety
    ///
    /// `raw` must be below [`MIN_ADDRESS`] or a live object of this heap.
    pub unsafe fn shade(&mut self, raw: u64) {
        if self.marking {
            // SAFETY: guaranteed by the caller.
            unsafe { Marker { heap: self }.mark(raw) };
        }
    }

    /// Full write barrier for storing reference `val` into heap object
    /// `container`: marks `container`'s page dirty for generational sticky-mark
    /// minor GCs and shades `val` when an incremental major cycle is active.
    ///
    /// # Safety
    ///
    /// `container` and `val` must each be below [`MIN_ADDRESS`] or a live
    /// object of this heap.
    #[inline(always)]
    pub unsafe fn write_barrier(&mut self, container: u64, val: u64) {
        if val >= MIN_ADDRESS {
            if container >= MIN_ADDRESS {
                let addr = container as usize;
                let base = addr & !(ARENA_SIZE - 1);
                let page = (addr - base) >> PAGE_SHIFT;
                // SAFETY: `container` lies in an arena whose page 0 holds
                // `ArenaHeader`.
                unsafe {
                    (*(base as *mut ArenaHeader)).dirty_page[page] = 1;
                }
            }
            if self.marking {
                // SAFETY: guaranteed by the caller.
                unsafe { Marker { heap: self }.mark(val) };
            }
        }
    }

    /// The write barrier for several references stored into `container`
    /// ([`Heap::write_barrier`]).
    ///
    /// # Safety
    ///
    /// As for [`Heap::write_barrier`].
    pub unsafe fn write_barrier_all(&mut self, container: u64, vals: &[u64]) {
        // (Not marking, the first tells all there is to tell.)
        let refs = vals.iter().filter(|v| **v >= MIN_ADDRESS);
        for &val in refs.take(if self.marking { usize::MAX } else { 1 }) {
            // SAFETY: guaranteed by the caller.
            unsafe { self.write_barrier(container, val) };
        }
    }

    /// The write barrier for `count` slots of `container`, an object of
    /// [`Trace::Slots`], about to be copied within it from `from` on to `to`
    /// on.
    ///
    /// Marks only those that leave the part of it not scanned yet for the part
    /// scanned already. Scanned completely, all it holds is marked; not
    /// scanned at all, all of it will be.
    ///
    /// # Safety
    ///
    /// `container` must be a live object of this heap with these slots, which
    /// hold live objects or values below [`MIN_ADDRESS`].
    #[cold]
    pub unsafe fn move_slots(&mut self, container: u64, to: u32, from: u32, count: u32) {
        let (to, from, count) = (to as usize, from as usize, count as usize);
        let chunk = (self.mark_chunks.iter()).find(|c| c.obj.as_ptr() as u64 == container);
        let Some(&ArrayChunk { obj, next }) = chunk else {
            return;
        };
        // SAFETY: a live object, its type registered with this heap.
        let trace = unsafe { self.types.pointers((*obj.as_ptr()).type_id) };
        let Pointers::Slots(start) = trace else {
            unreachable!("only slot arrays are chunked");
        };
        // (Those from `next` on that land before it.)
        let end = (next + from.saturating_sub(to)).min(from + count);
        for i in next.max(from)..end {
            // SAFETY: a slot of the object, as the caller guarantees.
            unsafe {
                let slot = obj.as_ptr().cast::<u8>().add(start + i * 8);
                Marker { heap: self }.mark((slot as *const u64).read());
            }
        }
    }

    /// Clears all sticky mark bits before starting a full (major) collection.
    fn clear_all_marks(&mut self) {
        for span in &mut self.spans {
            if span.kind != SpanKind::Free {
                span.mark = [0; MAX_SPAN_WORDS];
            }
        }
        self.old_bytes = 0;
    }

    /// Clears all per-page remembered-set dirty flags across every arena.
    fn clear_dirty_pages(&mut self) {
        for arena in &self.arenas {
            let header = arena.base.as_ptr() as *mut ArenaHeader;
            // SAFETY: page 0 of every arena holds `ArenaHeader`.
            unsafe { (*header).dirty_page = [0; PAGES_PER_ARENA] };
        }
    }

    /// To be called at the end of a collection: how large the heap may be
    /// before the next, whatever is live.
    fn pace(&mut self) {
        if self.config.min_heap >= self.config.burst_heap {
            return;
        }
        let now = std::time::Instant::now();
        let before = self.collected.replace(now);
        let burst = before.is_some_and(|t| now.duration_since(t) < BURST_INTERVAL);
        self.min_heap = if burst {
            (self.min_heap * 2).min(self.config.burst_heap)
        } else {
            self.config.min_heap
        };
    }

    /// Young-generation allocation budget between minor collections.
    fn minor_budget(&self) -> usize {
        let grown = self.old_bytes / 100 * self.config.gc_percent as usize;
        let cap = self.config.min_heap.max(4 << 20);
        grown.min(cap)
    }

    /// Does some collection work at a safepoint (when
    /// [`Heap::should_collect`]): runs a fast sticky-mark minor collection when
    /// old-generation live bytes are below `major_threshold`, or starts/steps/
    /// finishes an incremental major collection otherwise.
    /// `roots` must report every live reference.
    pub fn step(&mut self, mut roots: impl FnMut(&mut Marker<'_>)) {
        if !self.marking {
            let limit = self.config.memory_limit;
            let need_major = self.old_bytes == 0
                || self.old_bytes >= self.major_threshold
                || (limit > 0 && self.old_bytes >= limit * 3 / 4);
            if !need_major {
                let start = std::time::Instant::now();
                self.minor_collect(&mut roots);
                self.record_pause(start.elapsed());
                return;
            }
            if !self.config.incremental {
                self.collect(roots);
                return;
            }
            let start = std::time::Instant::now();
            // Start incremental major cycle: complete pending sweeping, reset
            // sticky mark bits, mark roots, and resume mutator.
            self.finish_sweep();
            self.runs.fill(Run::default());
            self.clear_all_marks();
            self.marking = true;
            self.mark_start_bytes = self.stats.bytes_in_use;
            self.mark_last_bytes = self.stats.bytes_in_use;
            let mut marker = Marker { heap: self };
            roots(&mut marker);
            self.record_pause(start.elapsed());
            return;
        }
        if !self.config.incremental {
            self.collect(roots);
            return;
        }
        let start = std::time::Instant::now();
        let budget = self.pacer_budget();
        self.mark_last_bytes = self.stats.bytes_in_use;
        let done = Marker { heap: self }.drain_some(budget);
        // Finish when the work is done, or when the program allocates
        // much faster than marking proceeds.
        let limit = self.config.memory_limit;
        if done
            || self.stats.bytes_in_use >= self.threshold.saturating_mul(2)
            || (limit > 0 && self.stats.bytes_in_use >= limit)
        {
            self.finish_major(&mut roots);
            self.stats.incremental_collections += 1;
        }
        self.record_pause(start.elapsed());
    }

    /// The program let go of a lot: while it is idle ([`Heap::idle_step`]) a
    /// full collection is worth doing, however little it allocates.
    pub fn collect_soon(&mut self) {
        self.soon = true;
    }

    /// Does some of a collection that will be due soon, for a program that
    /// has nothing to do at the moment: a fraction of a millisecond, but for
    /// what a minor collection or the end of a full one takes. `false`: there
    /// is nothing worth doing. `roots` must report every live reference.
    pub fn idle_step(&mut self, mut roots: impl FnMut(&mut Marker<'_>)) -> bool {
        if !self.marking {
            let live = self.stats.live_after_last_gc;
            let room = self.threshold.saturating_sub(live);
            let used = self.stats.bytes_in_use.saturating_sub(live);
            if !self.config.incremental || !(self.soon || used >= room / 4 * 3) {
                return false;
            }
            if self.soon {
                self.major_threshold = 0;
            }
            self.step(roots);
        } else if (Marker { heap: self }).drain_some(IDLE_WORK) {
            self.finish_major(&mut roots);
            self.stats.incremental_collections += 1;
        }
        true
    }

    /// Sticky-mark minor collection: leaves old-generation `mark` bits intact,
    /// traces only from dirty pages (old->young references) and roots into
    /// unmarked young objects, and queues only `young_spans` for lazy sweeping.
    fn minor_collect(&mut self, roots: &mut impl FnMut(&mut Marker<'_>)) {
        self.finish_sweep();
        self.runs.fill(Run::default());
        {
            let mut marker = Marker { heap: self };
            marker.scan_dirty_pages();
            roots(&mut marker);
            marker.drain();
        }
        self.drain_ephemerons();
        if self.config.verify {
            self.verify_reachable(roots);
        }
        self.clear_dead_weaks();
        self.finalize_unmarked();
        for s in 0..2 {
            for class in 0..CLASS_SIZES.len() {
                let cur = self.current[s][class];
                if cur != NO_SPAN && self.spans[cur as usize].has_young {
                    self.current[s][class] = NO_SPAN;
                }
            }
        }
        self.unswept.clear();
        let young = std::mem::take(&mut self.young_spans);
        for id in young {
            let span = &mut self.spans[id as usize];
            if span.kind != SpanKind::Free && span.has_young {
                span.has_young = false;
                self.unswept.push(id);
            }
        }
        let promoted = std::mem::take(&mut self.marked_bytes);
        self.old_bytes += promoted;
        self.stats.bytes_in_use = self.old_bytes;
        self.stats.collections += 1;
        self.stats.live_after_last_gc = self.old_bytes;
        self.pace();
        let nursery = self.minor_budget();
        self.threshold = (self.old_bytes + nursery).max(self.min_heap);
        let limit = self.config.memory_limit;
        if limit > 0 {
            self.threshold = self
                .threshold
                .min(limit.max(self.old_bytes + self.old_bytes / 8));
        }
    }

    /// Computes the dynamic incremental mark budget for this step based on
    /// allocation pace and proximity to the collection ceiling.
    fn pacer_budget(&self) -> usize {
        let mut goal = self.threshold.saturating_mul(2);
        if self.config.memory_limit > 0 {
            goal = goal.min(self.config.memory_limit);
        }
        let cur = self.stats.bytes_in_use;
        let span = goal.saturating_sub(self.mark_start_bytes).max(1);
        let used = cur.saturating_sub(self.mark_start_bytes);
        // Smoothly ramp up work as heap approaches the ceiling (1x -> 2x ->
        // 4x).
        let base = if used >= span * 3 / 4 {
            MARK_BUDGET * 4
        } else if used >= span / 2 {
            MARK_BUDGET * 2
        } else {
            MARK_BUDGET
        };
        // Proportional mark assist when a single step jumped by many bytes
        // (e.g., large object allocations).
        let delta = cur.saturating_sub(self.mark_last_bytes);
        let assist = delta / 64;
        base.saturating_add(assist).min(MAX_MARK_BUDGET)
    }

    /// Runs a full stop-the-world major collection (finishing the current
    /// incremental cycle, if any, and sweeping everything). `roots` must
    /// report every live reference by calling [`Marker::mark`].
    pub fn collect(&mut self, mut roots: impl FnMut(&mut Marker<'_>)) {
        let start = std::time::Instant::now();
        self.finish_sweep();
        if !self.marking {
            self.clear_all_marks();
        }
        self.finish_major(&mut roots);
        self.finish_sweep();
        self.record_pause(start.elapsed());
    }

    fn record_pause(&mut self, d: std::time::Duration) {
        let ns = d.as_nanos().min(u64::MAX as u128) as u64;
        let st = &mut self.stats;
        st.pauses += 1;
        st.pause_total_ns += ns;
        st.pause_max_ns = st.pause_max_ns.max(ns);
        let us = ns / 1000;
        let bucket = (64 - us.leading_zeros() as usize).min(PAUSE_BUCKETS - 1);
        st.pause_buckets[bucket] += 1;
    }

    /// Finishes a full (major) collection: marks from the roots (again, when
    /// an incremental cycle is in progress), leaves live `mark` bits sticky for
    /// subsequent minor collections, clears dirty pages, and queues all spans
    /// for lazy sweeping.
    fn finish_major(&mut self, roots: &mut impl FnMut(&mut Marker<'_>)) {
        // The unused slots of the runs are freed by the sweep.
        self.runs.fill(Run::default());
        let was_incremental = self.marking;
        {
            let mut marker = Marker { heap: self };
            roots(&mut marker);
            marker.drain();
        }
        self.drain_ephemerons();
        if self.config.verify && was_incremental {
            self.verify_reachable(roots);
        }
        self.marking = false;
        self.clear_dead_weaks();
        self.finalize_unmarked();
        self.clear_dirty_pages();
        // Sweeping is lazy: the spans are swept as the allocator needs
        // them. The live data is what was marked.
        for list in self.partial.iter_mut().flatten() {
            list.clear();
        }
        for current in self.current.iter_mut().flatten() {
            *current = NO_SPAN;
        }
        self.young_spans.clear();
        self.unswept.clear();
        for (id, span) in self.spans.iter_mut().enumerate() {
            span.has_young = false;
            if span.kind != SpanKind::Free {
                self.unswept.push(id as u32);
            }
        }
        self.soon = false;
        let live = std::mem::take(&mut self.marked_bytes);
        self.old_bytes = live;
        self.stats.bytes_in_use = live;
        self.stats.collections += 1;
        self.stats.live_after_last_gc = live;
        self.pace();
        let grown = live / 100 * self.config.gc_percent as usize;
        self.major_threshold = (live + grown).max(self.min_heap);
        let nursery = self.minor_budget();
        self.threshold = (live + nursery).max(self.min_heap);
        let limit = self.config.memory_limit;
        if limit > 0 {
            // Collect earlier near the limit, but not continuously.
            self.threshold = self.threshold.min(limit.max(live + live / 8));
            self.major_threshold = self.major_threshold.min(limit.max(live + live / 4));
        }
    }

    /// Sweeps unswept spans until one of size class `class` has free
    /// slots; returns it.
    fn sweep_for(&mut self, class: usize, scan: bool) -> Option<u32> {
        let s = scan as usize;
        while let Some(id) = self.unswept.pop() {
            if self.try_recycle_empty_span(id, class, scan) {
                return Some(id);
            }
            self.sweep_span(id);
            if let Some(found) = self.partial[s][class].pop() {
                return Some(found);
            }
        }
        None
    }

    /// If `id` is a completely dead small span of `(class, scan)`, resets it in
    /// place for immediate reuse without releasing and re-allocating pages.
    fn try_recycle_empty_span(&mut self, id: u32, class: usize, scan: bool) -> bool {
        let span = &mut self.spans[id as usize];
        if span.kind != SpanKind::Small || span.class as usize != class || span.scan != scan {
            return false;
        }
        let words = span.words as usize;
        let mut any = 0u64;
        for &m in &span.mark[..words] {
            any |= m;
        }
        if any != 0 {
            return false;
        }
        if cfg!(debug_assertions) {
            let base = span.base_ptr();
            let len = span.n_pages as usize * PAGE_SIZE;
            // SAFETY: the span has no live objects.
            unsafe { std::ptr::write_bytes(base, 0xdd, len) };
        }
        span.alloc = [0; MAX_SPAN_WORDS];
        span.live = 0;
        span.cursor = 0;
        let (arena, first, n) = (span.arena, span.first_page as usize, span.n_pages as usize);
        let header = self.header_of(arena);
        for p in first..(first + n).min(PAGES_PER_ARENA) {
            // SAFETY: `p < PAGES_PER_ARENA`.
            unsafe { (*header).dirty_page[p] = 0 };
        }
        true
    }

    /// Sweeps all remaining spans, then returns unused arenas.
    fn finish_sweep(&mut self) {
        if self.unswept.is_empty() {
            return;
        }
        while let Some(id) = self.unswept.pop() {
            self.sweep_span(id);
        }
        // (Those the heap is expected to need before the next collection are
        // kept, up to the collection threshold: it avoids unmapping and
        // faulting in the same memory again every cycle.)
        let empty = !1u128;
        let busy = self
            .arenas
            .iter()
            .filter(|a| a.huge || a.free_pages != empty);
        let keep = (self.threshold / ARENA_SIZE).saturating_sub(busy.count());
        self.release_empty_arenas(keep.max(1));
        for arena in self.arenas.iter_mut().filter(|a| !a.huge) {
            // (Pages that were free at the last collection too: hot churn
            // pages are not given back.)
            arena.scavenge(arena.idle_free_pages, MIN_SCAVENGE_PAGES);
            arena.idle_free_pages = arena.free_pages;
        }
    }

    /// Gives all memory that no object uses back to the system: for a
    /// program that is idle, after a collection ([`Heap::collect`]).
    pub fn trim(&mut self) {
        self.finish_sweep();
        self.release_empty_arenas(0);
        for arena in self.arenas.iter_mut().filter(|a| !a.huge) {
            arena.scavenge(!0, 1);
        }
    }

    #[inline]
    fn is_marked_ptr(&self, obj: NonNull<ObjHeader>) -> bool {
        let (span_id, index) = self.locate(obj);
        let span = &self.spans[span_id as usize];
        span.mark[(index >> 6) as usize] & (1u64 << (index & 63)) != 0
    }

    #[inline]
    fn is_marked_raw(&self, raw: u64) -> bool {
        if raw < MIN_ADDRESS {
            return false;
        }
        // SAFETY: `raw >= MIN_ADDRESS` is a live heap object address.
        self.is_marked_ptr(unsafe { NonNull::new_unchecked(raw as *mut ObjHeader) })
    }

    /// Ephemeron fixpoint tracing: for every live ephemeron whose weak `key` is
    /// marked, marks its `value` and drains the mark stack until convergence.
    fn drain_ephemerons(&mut self) {
        if self.ephemerons.is_empty() {
            return;
        }
        loop {
            let mut progressed = false;
            let n = self.ephemerons.len();
            for i in 0..n {
                let ep = self.ephemerons[i];
                if !self.is_marked_ptr(ep) {
                    continue;
                }
                // SAFETY: live ephemeron has `key` at +8 and `value` at +16.
                let (key, val) = unsafe {
                    let body = ep.as_ptr().cast::<u8>().add(HEADER_SIZE);
                    (
                        (body as *const u64).read(),
                        (body.add(8) as *const u64).read(),
                    )
                };
                if key >= MIN_ADDRESS
                    && self.is_marked_raw(key)
                    && val >= MIN_ADDRESS
                    && !self.is_marked_raw(val)
                {
                    // SAFETY: marked values are live objects or below
                    // `MIN_ADDRESS`.
                    unsafe { Marker { heap: self }.mark(val) };
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
            Marker { heap: self }.drain();
        }
    }

    /// Clears weak references and ephemerons whose target/key is unmarked, and
    /// drops tracking entries for unreachable weak objects before sweep.
    fn clear_dead_weaks(&mut self) {
        let mut i = 0;
        while i < self.weak_cells.len() {
            let cell = self.weak_cells[i];
            if !self.is_marked_ptr(cell) {
                self.weak_cells.swap_remove(i);
                continue;
            }
            // SAFETY: live weak cell stores `target` at +8.
            let target_ptr = unsafe { cell.as_ptr().cast::<u8>().add(HEADER_SIZE) as *mut u64 };
            let target = unsafe { target_ptr.read() };
            if target >= MIN_ADDRESS && !self.is_marked_raw(target) {
                unsafe { target_ptr.write(0) };
            }
            i += 1;
        }
        let mut j = 0;
        while j < self.ephemerons.len() {
            let ep = self.ephemerons[j];
            if !self.is_marked_ptr(ep) {
                self.ephemerons.swap_remove(j);
                continue;
            }
            // SAFETY: live ephemeron stores `key` at +8 and `value` at +16.
            let body = unsafe { ep.as_ptr().cast::<u8>().add(HEADER_SIZE) };
            let key = unsafe { (body as *const u64).read() };
            if key >= MIN_ADDRESS && !self.is_marked_raw(key) {
                unsafe {
                    (body as *mut u64).write(0);
                    (body.add(8) as *mut u64).write(0);
                }
            }
            j += 1;
        }
    }

    /// Verification pass (`Config::verify`): independently performs a full STW
    /// mark from `roots` and asserts every truly reachable object was already
    /// marked by the preceding minor/incremental GC.
    fn verify_reachable(&mut self, roots: &mut impl FnMut(&mut Marker<'_>)) {
        let saved_marks: Vec<[u64; MAX_SPAN_WORDS]> = self.spans.iter().map(|s| s.mark).collect();
        let saved_marked_bytes = self.marked_bytes;
        let saved_old_bytes = self.old_bytes;
        let saved_marking = self.marking;
        self.marking = false;
        self.marked_bytes = 0;
        for span in &mut self.spans {
            if span.kind != SpanKind::Free {
                span.mark = [0; MAX_SPAN_WORDS];
            }
        }
        {
            let mut marker = Marker { heap: self };
            roots(&mut marker);
            marker.drain();
        }
        self.drain_ephemerons();
        let mut missing: Option<(usize, usize, u64)> = None;
        for (id, span) in self.spans.iter().enumerate() {
            if span.kind == SpanKind::Free {
                continue;
            }
            for w in 0..(span.words as usize) {
                let diff = span.mark[w] & !saved_marks[id][w];
                if diff != 0 {
                    missing = Some((id, w, diff));
                    break;
                }
            }
            if missing.is_some() {
                break;
            }
        }
        for (span, saved) in self.spans.iter_mut().zip(saved_marks) {
            span.mark = saved;
        }
        self.marked_bytes = saved_marked_bytes;
        self.old_bytes = saved_old_bytes;
        self.marking = saved_marking;
        if let Some((span_id, word, diff)) = missing {
            let slot = word * 64 + diff.trailing_zeros() as usize;
            let span = &self.spans[span_id];
            panic!(
                "gc_verify failed: missed reachable object at span {span_id} slot {slot} (kind={:?}, obj_size={})",
                span.kind, span.obj_size
            );
        }
    }

    /// Runs the finalizers of unreachable finalizable objects.
    fn finalize_unmarked(&mut self) {
        let mut i = 0;
        while i < self.finalizable.len() {
            let obj = self.finalizable[i];
            let (span_id, index) = self.locate(obj);
            let span = &self.spans[span_id as usize];
            let marked = span.mark[(index / 64) as usize] & (1 << (index % 64)) != 0;
            if marked {
                i += 1;
                continue;
            }
            self.finalizable.swap_remove(i);
            // SAFETY: the object is unreachable but not yet swept.
            let ty = unsafe { (*obj.as_ptr()).type_id };
            if let Some(f) = self.types.finalizer(ty) {
                // SAFETY: the finalizer belongs to the object's type.
                unsafe { f(obj) };
            }
        }
    }

    /// Frees the unmarked objects of a span (marked in the last cycle).
    fn sweep_span(&mut self, id: u32) {
        let span = &mut self.spans[id as usize];
        match span.kind {
            SpanKind::Free => {}
            SpanKind::Small => {
                let words = span.words as usize;
                if !cfg!(debug_assertions) {
                    let mut any = 0u64;
                    for &m in &span.mark[..words] {
                        any |= m;
                    }
                    if any == 0 {
                        span.live = 0;
                        span.cursor = 0;
                        self.release_span(id);
                        return;
                    }
                }
                let base = span.base_ptr();
                let size = span.obj_size as usize;
                let mut live = 0;
                for w in 0..words {
                    let a = &mut span.alloc[w];
                    let m = &mut span.mark[w];
                    if cfg!(debug_assertions) {
                        // Poison freed slots so that use-after-free bugs
                        // fail fast in tests.
                        let mut freed = *a & !*m;
                        while freed != 0 {
                            let bit = freed.trailing_zeros() as usize;
                            freed &= freed - 1;
                            // SAFETY: the slot lies inside the span and is
                            // unreachable.
                            unsafe {
                                std::ptr::write_bytes(base.add((w * 64 + bit) * size), 0xdd, size)
                            };
                        }
                    }
                    *a &= *m;
                    live += a.count_ones();
                    debug_assert_eq!(*m & !*a, 0);
                }
                span.live = live;
                span.cursor = 0;
                if live == 0 {
                    self.release_span(id);
                } else if !span.is_full() {
                    let s = span.scan as usize;
                    let class = span.class as usize;
                    if self.current[s][class] != id {
                        self.partial[s][class].push(id);
                    }
                }
            }
            SpanKind::Large => {
                if span.mark[0] & 1 == 0 {
                    self.release_span(id);
                }
            }
        }
    }

    fn release_span(&mut self, id: u32) {
        let span = &mut self.spans[id as usize];
        let (arena, first, n) = (span.arena, span.first_page, span.n_pages as usize);
        if span.kind == SpanKind::Small {
            let s = span.scan as usize;
            let class = span.class as usize;
            if self.current[s][class] == id {
                self.current[s][class] = NO_SPAN;
            }
        }
        if cfg!(debug_assertions) {
            let base = span.base_ptr();
            let len = (n * PAGE_SIZE).min(if span.kind == SpanKind::Large {
                span.obj_size as usize
            } else {
                n * PAGE_SIZE
            });
            // SAFETY: the span's memory is no longer used.
            unsafe { std::ptr::write_bytes(base, 0xdd, len) };
        }
        span.kind = SpanKind::Free;
        span.div_magic = 0;
        span.obj_bytes_scan = 0;
        span.words = 0;
        span.has_young = false;
        span.alloc = [0; MAX_SPAN_WORDS];
        span.mark = [0; MAX_SPAN_WORDS];
        let a = &mut self.arenas[arena as usize];
        if a.huge {
            a.free_pages = !1u128;
        } else {
            let mask: u128 = if n == 128 { !0 } else { (1u128 << n) - 1 };
            a.free_pages |= mask << first;
        }
        let header = self.header_of(arena);
        for p in first as usize..(first as usize + n).min(PAGES_PER_ARENA) {
            // SAFETY: the header occupies the first page of the arena.
            unsafe {
                (*header).page_span[p] = NO_SPAN;
                (*header).dirty_page[p] = 0;
            }
        }
        self.free_span_slots.push(id);
    }

    /// Returns arenas without any span to the system, except `keep`.
    fn release_empty_arenas(&mut self, mut keep: usize) {
        let all_free = !1u128;
        let mut i = 0;
        while i < self.arenas.len() {
            let empty = self.arenas[i].free_pages == all_free;
            if empty && !self.arenas[i].huge && keep > 0 {
                keep -= 1;
                i += 1;
                continue;
            }
            if empty {
                let arena = self.arenas.swap_remove(i);
                self.stats.arena_bytes -= arena.layout.size();
                // SAFETY: allocated in `new_arena` with this layout; no span
                // refers to it any more.
                unsafe { crate::mem::free(arena.base, arena.layout) };
                // The arena that moved into slot `i` changes index.
                let moved = self.arenas.len() as u32;
                if (i as u32) < moved {
                    for span in &mut self.spans {
                        if span.kind != SpanKind::Free && span.arena == moved {
                            span.arena = i as u32;
                        }
                    }
                }
            } else {
                i += 1;
            }
        }
        self.stats.arenas = self.arenas.len();
    }
}

/// Values below this are never object addresses (the first page of the
/// address space is never mapped), so the collector ignores them; the VM
/// uses 0 for `undefined` and a small constant for `null`.
pub const MIN_ADDRESS: u64 = 4096;

/// Marks objects reachable from the roots.
pub struct Marker<'a> {
    heap: &'a mut Heap,
}

impl Marker<'_> {
    /// Marks a raw reference; values below [`MIN_ADDRESS`] are ignored.
    ///
    /// # Safety
    ///
    /// `raw` must be below [`MIN_ADDRESS`] or a live object of the heap.
    #[inline(always)]
    pub unsafe fn mark(&mut self, raw: u64) {
        if raw >= MIN_ADDRESS {
            // SAFETY: not null.
            self.mark_ptr(unsafe { NonNull::new_unchecked(raw as *mut ObjHeader) });
        }
    }

    #[inline(always)]
    fn mark_ptr(&mut self, obj: NonNull<ObjHeader>) {
        let (span_id, index) = self.heap.locate(obj);
        // SAFETY: `span_id` and `index` come from `locate` on a live object.
        let span = unsafe { self.heap.spans.get_unchecked_mut(span_id as usize) };
        let w = (index >> 6) as usize;
        let bit = 1u64 << (index & 63);
        let word = unsafe { span.mark.get_unchecked_mut(w) };
        if *word & bit != 0 {
            return;
        }
        *word |= bit;
        let obs = span.obj_bytes_scan;
        self.heap.marked_bytes += (obs & !1) as usize;
        if (obs & 1) != 0 {
            self.heap.mark_stack.push(obj);
        }
    }

    /// Scans at most `budget` work units (chunking large pointer-slot arrays
    /// so no single array stalls a step); returns whether all work is done.
    fn drain_some(&mut self, budget: usize) -> bool {
        let mut work = 0usize;
        while work < budget {
            if let Some(chunk) = self.heap.mark_chunks.pop() {
                work += self.scan_array_chunk(chunk.obj, chunk.next, true);
                continue;
            }
            let Some(obj) = self.heap.mark_stack.pop() else {
                return true;
            };
            #[cfg(target_arch = "x86_64")]
            if let Some(&next) = self.heap.mark_stack.last() {
                unsafe {
                    std::arch::x86_64::_mm_prefetch(
                        next.as_ptr() as *const i8,
                        std::arch::x86_64::_MM_HINT_T0,
                    );
                }
            }
            work += self.scan(obj, true);
        }
        self.heap.mark_stack.is_empty() && self.heap.mark_chunks.is_empty()
    }

    /// Scans all dirty pages across every arena for old (`mark == 1`) objects
    /// that may hold newly stored references to young (`mark == 0`) objects.
    fn scan_dirty_pages(&mut self) {
        let n_arenas = self.heap.arenas.len();
        for ai in 0..n_arenas {
            let header = self.heap.arenas[ai].base.as_ptr() as *mut ArenaHeader;
            // Fast scan 8 dirty-page bytes per load (16 u64 words per
            // arena). SAFETY: page 0 of every arena holds `ArenaHeader`.
            let dirty_words = unsafe { (*header).dirty_page.as_ptr() as *const u64 };
            for w in 0..(PAGES_PER_ARENA / 8) {
                // SAFETY: `w < 16` stays inside `dirty_page: [u8; 128]`.
                let word = unsafe { dirty_words.add(w).read_unaligned() };
                if word == 0 {
                    continue;
                }
                for b in 0..8 {
                    if ((word >> (b * 8)) & 0xFF) == 0 {
                        continue;
                    }
                    let page = w * 8 + b;
                    // Re-check because scanning a multi-page span clears all
                    // its pages. SAFETY: `page < PAGES_PER_ARENA`.
                    if unsafe { (*header).dirty_page[page] } == 0 {
                        continue;
                    }
                    let span_id = unsafe { (*header).page_span[page] };
                    if span_id == NO_SPAN {
                        unsafe { (*header).dirty_page[page] = 0 };
                        continue;
                    }
                    self.scan_dirty_span(span_id);
                }
            }
        }
    }

    /// Clears the dirty flags of `span_id` and scans every already-marked (old)
    /// object in it.
    fn scan_dirty_span(&mut self, span_id: u32) {
        let (kind, scan, base, obj_size, words, marks, arena, first, n_pages) = {
            let span = &self.heap.spans[span_id as usize];
            (
                span.kind,
                span.scan,
                span.base,
                span.obj_size as usize,
                span.words as usize,
                span.mark,
                span.arena,
                span.first_page as usize,
                span.n_pages as usize,
            )
        };
        let header = self.heap.header_of(arena);
        for p in first..(first + n_pages).min(PAGES_PER_ARENA) {
            // SAFETY: `p < PAGES_PER_ARENA`.
            unsafe { (*header).dirty_page[p] = 0 };
        }
        if !scan {
            return;
        }
        match kind {
            SpanKind::Free => {}
            SpanKind::Small => {
                for (w, &bits_init) in marks.iter().enumerate().take(words) {
                    let mut bits = bits_init;
                    while bits != 0 {
                        let bit = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        let addr = base + (w * 64 + bit) * obj_size;
                        // SAFETY: every marked slot is a live allocated object.
                        let obj = unsafe { NonNull::new_unchecked(addr as *mut ObjHeader) };
                        self.scan(obj, false);
                    }
                }
            }
            SpanKind::Large => {
                if (marks[0] & 1) != 0 {
                    // SAFETY: large marked span holds a live object at `base`.
                    let obj = unsafe { NonNull::new_unchecked(base as *mut ObjHeader) };
                    self.scan(obj, false);
                }
            }
        }
    }

    fn drain(&mut self) {
        loop {
            if let Some(chunk) = self.heap.mark_chunks.pop() {
                self.scan_array_chunk(chunk.obj, chunk.next, false);
            } else if let Some(obj) = self.heap.mark_stack.pop() {
                #[cfg(target_arch = "x86_64")]
                if let Some(&next) = self.heap.mark_stack.last() {
                    unsafe {
                        std::arch::x86_64::_mm_prefetch(
                            next.as_ptr() as *const i8,
                            std::arch::x86_64::_MM_HINT_T0,
                        );
                    }
                }
                self.scan(obj, false);
            } else {
                break;
            }
        }
    }

    fn scan_array_chunk(
        &mut self,
        obj: NonNull<ObjHeader>,
        start_idx: usize,
        chunked: bool,
    ) -> usize {
        // SAFETY: `obj` is a live object of this heap.
        let header = unsafe { *obj.as_ptr() };
        let base = obj.as_ptr() as *const u8;
        let len = header.aux as usize;
        if start_idx >= len {
            return 1;
        }
        let end = if chunked {
            (start_idx + ARRAY_CHUNK_SLOTS).min(len)
        } else {
            len
        };
        // SAFETY: `type_id` was registered with this heap.
        match unsafe { self.heap.types.pointers(header.type_id) } {
            Pointers::Slots(start) => {
                for i in start_idx..end {
                    // SAFETY: the object holds `aux` pointer slots.
                    let v = unsafe { (base.add(start + i * 8) as *const u64).read() };
                    // SAFETY: marked values are live objects or below
                    // `MIN_ADDRESS`.
                    unsafe { self.mark(v) };
                }
            }
            _ => unreachable!("only slot arrays are chunked"),
        }
        if end < len {
            self.heap.mark_chunks.push(ArrayChunk { obj, next: end });
        }
        ((end - start_idx) / SLOTS_PER_WORK).max(1)
    }

    #[inline]
    fn scan(&mut self, obj: NonNull<ObjHeader>, chunked: bool) -> usize {
        // SAFETY: `obj` is a live object of this heap.
        let header = unsafe { *obj.as_ptr() };
        let base = obj.as_ptr() as *const u8;
        // SAFETY: `type_id` was registered with this heap.
        match unsafe { self.heap.types.pointers(header.type_id) } {
            Pointers::None => 1,
            Pointers::Fields(offsets) => {
                // Fast paths for 1- and 2-field objects (boxes, cons, binary
                // tree nodes, arrays).
                match offsets.len() {
                    2 => {
                        let o0 = offsets[0] as usize;
                        let o1 = offsets[1] as usize;
                        let v0 = unsafe { (base.add(o0) as *const u64).read() };
                        let v1 = unsafe { (base.add(o1) as *const u64).read() };
                        // SAFETY: marked values are live objects or below
                        // `MIN_ADDRESS`.
                        unsafe { self.mark(v0) };
                        // SAFETY: marked values are live objects or below
                        // `MIN_ADDRESS`.
                        unsafe { self.mark(v1) };
                        1
                    }
                    1 => {
                        let o0 = offsets[0] as usize;
                        let v0 = unsafe { (base.add(o0) as *const u64).read() };
                        // SAFETY: marked values are live objects or below
                        // `MIN_ADDRESS`.
                        unsafe { self.mark(v0) };
                        1
                    }
                    len => {
                        // Use raw pointer + length rather than holding `&[u32]`
                        // across `&mut self` calls to `self.mark` (Stacked
                        // Borrows soundness).
                        let ptr = offsets.as_ptr();
                        for i in 0..len {
                            // SAFETY: marking registers no types, and `i <
                            // len`.
                            let off = unsafe { ptr.add(i).read() };
                            // SAFETY: the type says a pointer lives here.
                            let v = unsafe { (base.add(off as usize) as *const u64).read() };
                            // SAFETY: marked values are live objects or below
                            // `MIN_ADDRESS`.
                            unsafe { self.mark(v) };
                        }
                        1 + len / SLOTS_PER_WORK
                    }
                }
            }
            Pointers::Slots(_) => self.scan_array_chunk(obj, 0, chunked),
        }
    }
}

#[cfg(test)]
mod tests;
