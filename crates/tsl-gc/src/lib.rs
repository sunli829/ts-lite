//! The ts-lite garbage-collected heap (design doc section 4).
//!
//! Layout, following Go's runtime:
//!
//! * Memory comes in **arenas** of [`ARENA_SIZE`] bytes, aligned to their size.
//!   The first page of an arena holds an [`ArenaHeader`] that maps each page to
//!   the span that owns it, so the span of any object is found with a mask and
//!   two loads.
//! * A **span** is a run of [`PAGE_SIZE`] pages holding objects of a single
//!   size class, or one large object. Spans are either *scan* (their objects
//!   contain pointers) or *noscan* (the collector never looks inside them).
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

#[cfg(feature = "compressed-ptrs")]
mod cage;
mod size_class;

use std::{alloc::Layout, ptr::NonNull};

pub use size_class::{class_of, CLASS_SIZES, MAX_SMALL};

pub const PAGE_SIZE: usize = 8 << 10;
pub const ARENA_SIZE: usize = 1 << 20;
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
    /// 32-bit compressed pointers (M6.4e) at fixed byte offsets from the object
    /// start, decompressed relative to the containing object's 4 GiB cage.
    CompressedFields(Box<[u32]>),
    /// `aux` 32-bit compressed pointer slots starting at byte offset `start`.
    CompressedSlots { start: u32 },
}

/// Compresses a 64-bit heap pointer (or small sentinel `< MIN_ADDRESS`) to its
/// 32-bit low half inside the 4 GiB-aligned cage.
#[inline(always)]
pub fn compress_ptr(raw: u64) -> u32 {
    raw as u32
}

/// Decompresses a 32-bit compressed pointer using any live pointer `anchor`
/// from the same 4 GiB-aligned cage. Small sentinels (`< MIN_ADDRESS`, i.e.
/// `undefined = 0` and `null = 8`) pass through unchanged.
#[inline(always)]
pub fn decompress_ptr(anchor: u64, compressed: u32) -> u64 {
    let c = compressed as u64;
    if c < MIN_ADDRESS {
        c
    } else {
        (anchor & !0xFFFF_FFFFu64) | c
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

/// Index of the run for objects of size class `class` in [`Heap::runs_ptr`].
pub fn run_index(class: usize, scan: bool) -> usize {
    scan as usize * CLASS_SIZES.len() + class
}

/// Metadata in the first page of every arena.
#[repr(C)]
struct ArenaHeader {
    /// Span index owning each page, or [`NO_SPAN`].
    page_span: [u32; PAGES_PER_ARENA],
}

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

/// A partially-scanned large pointer-slot array (`Slots` / `CompressedSlots`).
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

/// Maximum bitmap words per span (`PAGE_SIZE / 16 / 64 == 8`, 512 slots).
const MAX_SPAN_WORDS: usize = 8;

/// Computes the 24-bit fixed-point reciprocal of `obj_size / 8` so slot index
/// is `((addr - base) >> 3) * magic >> 24` without hardware division.
#[inline]
fn span_div_magic(obj_size: u32) -> u32 {
    debug_assert!(obj_size >= 16 && obj_size.is_multiple_of(8));
    let s = obj_size >> 3;
    (1u32 << 24).div_ceil(s)
}

struct Span {
    kind: SpanKind,
    arena: u32,
    first_page: u32,
    n_pages: u32,
    /// Start address of the span (`arena.base + first_page * PAGE_SIZE`).
    base: usize,
    /// Slot size; for large objects the object size.
    obj_size: u32,
    /// Fixed-point reciprocal for `locate()`, or 0 for large/free spans.
    div_magic: u32,
    n_objs: u32,
    class: u8,
    words: u8,
    scan: bool,
    alloc: [u64; MAX_SPAN_WORDS],
    mark: [u64; MAX_SPAN_WORDS],
    /// Next slot to look at when allocating.
    cursor: u32,
    live: u32,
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

/// Tuning knobs (design doc 4.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Collect when the heap grows by this percentage over the live data
    /// of the last collection.
    pub gc_percent: u32,
    /// Never collect below this heap size.
    pub min_heap: usize,
    /// Mark incrementally (design doc 4.5, v2): marking is spread over
    /// the allocation slow paths, with a write barrier; only the start
    /// and the end of a cycle stop the program.
    pub incremental: bool,
    /// Soft limit of the heap size in bytes (0: none): collections start
    /// earlier as the heap approaches it (design doc 4.6).
    pub memory_limit: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            gc_percent: 100,
            min_heap: 4 << 20,
            incremental: true,
            memory_limit: 0,
        }
    }
}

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

/// Minimum contiguous free pages (8 * 8 KiB = 64 KiB) in a retained arena to
/// advise unused to the OS.
const MIN_SCAVENGE_PAGES: usize = 8;

/// Unswept spans swept at each run refill (besides those swept to find
/// space), so that sweeping finishes long before the next cycle.
const SWEEP_PER_REFILL: usize = 2;

/// A garbage-collected heap.
pub struct Heap {
    #[cfg(feature = "compressed-ptrs")]
    cage: cage::Cage,
    arenas: Vec<Arena>,
    spans: Vec<Span>,
    free_span_slots: Vec<u32>,
    /// Current allocation span per `[scan as usize][class]`.
    current: [Vec<u32>; 2],
    /// Spans with free slots per `[scan as usize][class]`.
    partial: [Vec<Vec<u32>>; 2],
    /// The current run per [`run_index`].
    runs: Box<[Run]>,
    types: Vec<Trace>,
    /// Finalizer of each type, if any.
    finalizers: Vec<Option<Finalizer>>,
    /// Live objects of types with finalizers.
    finalizable: Vec<NonNull<ObjHeader>>,
    stats: Stats,
    config: Config,
    threshold: usize,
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
            if let Some(f) = self.finalizers[ty as usize] {
                // SAFETY: the finalizer belongs to the object's type.
                unsafe { f(obj) };
            }
        }
        #[cfg(feature = "compressed-ptrs")]
        {
            // Dropping `self.cage` releases all arenas in a single OS call.
            self.arenas.clear();
        }
        #[cfg(not(feature = "compressed-ptrs"))]
        for arena in self.arenas.drain(..) {
            // SAFETY: allocated in `new_arena` with this layout.
            unsafe { std::alloc::dealloc(arena.base.as_ptr(), arena.layout) };
        }
    }
}

impl Heap {
    pub fn new(config: Config) -> Self {
        let n = CLASS_SIZES.len();
        Self {
            #[cfg(feature = "compressed-ptrs")]
            cage: cage::Cage::new(),
            arenas: Vec::new(),
            spans: Vec::new(),
            free_span_slots: Vec::new(),
            current: [vec![NO_SPAN; n], vec![NO_SPAN; n]],
            partial: [vec![Vec::new(); n], vec![Vec::new(); n]],
            runs: vec![Run::default(); 2 * n].into_boxed_slice(),
            types: Vec::new(),
            finalizers: Vec::new(),
            finalizable: Vec::new(),
            stats: Stats::default(),
            config,
            threshold: config.min_heap,
            mark_stack: Vec::new(),
            mark_chunks: Vec::new(),
            marking: false,
            marked_bytes: 0,
            mark_start_bytes: 0,
            mark_last_bytes: 0,
            unswept: Vec::new(),
        }
    }

    pub fn register_type(&mut self, trace: Trace) -> TypeId {
        self.types.push(trace);
        self.finalizers.push(None);
        TypeId(self.types.len() as u32 - 1)
    }

    /// Registers a type whose objects run `finalizer` when they are
    /// collected or when the heap is dropped.
    pub fn register_finalized_type(&mut self, trace: Trace, finalizer: Finalizer) -> TypeId {
        let ty = self.register_type(trace);
        self.finalizers[ty.0 as usize] = Some(finalizer);
        ty
    }

    pub fn stats(&self) -> Stats {
        Stats {
            bytes_in_use: self.stats.bytes_in_use - self.unused_run_bytes(),
            ..self.stats
        }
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
        let scan = !matches!(self.types[ty.0 as usize], Trace::Leaf);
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
            if self.finalizers[ty.0 as usize].is_some() {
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
        debug_assert!(matches!(self.types[ty.0 as usize], Trace::Leaf));
        debug_assert!(self.finalizers[ty.0 as usize].is_none());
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
        debug_assert!(self.finalizers[ty.0 as usize].is_none());
        let scan = !matches!(self.types[ty.0 as usize], Trace::Leaf);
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
        // Lazy sweeping makes progress with allocation.
        for _ in 0..SWEEP_PER_REFILL {
            let Some(id) = self.unswept.pop() else { break };
            self.sweep_span(id);
        }
        loop {
            let span_id = self.current[s][class];
            if span_id != NO_SPAN {
                if let Some(run) = self.take_run(span_id) {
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
            kind: SpanKind::Free,
            arena: 0,
            first_page: 0,
            n_pages: 0,
            base: 0,
            obj_size: 0,
            div_magic: 0,
            n_objs: 0,
            class: 0,
            words: 0,
            scan: false,
            alloc: [0; MAX_SPAN_WORDS],
            mark: [0; MAX_SPAN_WORDS],
            cursor: 0,
            live: 0,
        });
        self.spans.len() as u32 - 1
    }

    fn new_small_span(&mut self, class: usize, scan: bool) -> u32 {
        let obj_size = CLASS_SIZES[class] as usize;
        let n_pages = (obj_size * 8).div_ceil(PAGE_SIZE).max(1);
        let n_objs = (n_pages * PAGE_SIZE / obj_size) as u32;
        let (arena, first_page) = self.alloc_pages(n_pages);
        let id = self.new_span_slot();
        let words = (n_objs as usize).div_ceil(64);
        debug_assert!(words <= MAX_SPAN_WORDS);
        let base =
            self.arenas[arena as usize].base.as_ptr() as usize + first_page as usize * PAGE_SIZE;
        self.spans[id as usize] = Span {
            kind: SpanKind::Small,
            arena,
            first_page,
            n_pages: n_pages as u32,
            base,
            obj_size: obj_size as u32,
            div_magic: span_div_magic(obj_size as u32),
            n_objs,
            class: class as u8,
            words: words as u8,
            scan,
            alloc: [0; MAX_SPAN_WORDS],
            mark: [0; MAX_SPAN_WORDS],
            cursor: 0,
            live: 0,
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
            kind: SpanKind::Large,
            arena,
            first_page,
            n_pages: n_pages as u32,
            base,
            obj_size: size as u32,
            div_magic: 0,
            n_objs: 1,
            class: 0,
            words: 1,
            scan,
            alloc,
            mark: [0; MAX_SPAN_WORDS],
            cursor: 0,
            live: 1,
        };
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
                if arena.huge {
                    continue;
                }
                let mut start = 1;
                while start + n <= PAGES_PER_ARENA {
                    let want = mask << start;
                    if arena.free_pages & want == want {
                        arena.free_pages &= !want;
                        arena.idle_free_pages &= !want;
                        arena.scavenged_pages &= !want;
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
        #[cfg(feature = "compressed-ptrs")]
        let base = self.cage.alloc_arena(size);
        #[cfg(not(feature = "compressed-ptrs"))]
        let base = {
            // SAFETY: the layout has a non-zero size.
            let raw = unsafe { std::alloc::alloc(layout) };
            match NonNull::new(raw) {
                Some(p) => p,
                None => std::alloc::handle_alloc_error(layout),
            }
        };
        // SAFETY: the first page is ours; initialize the header.
        unsafe {
            (base.as_ptr() as *mut ArenaHeader).write(ArenaHeader {
                page_span: [NO_SPAN; PAGES_PER_ARENA],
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
        let page = (addr - base) >> 13; // PAGE_SIZE == 8192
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

    /// Whether an incremental marking cycle is in progress (stores of
    /// references into heap objects must then call [`Heap::shade`]).
    pub fn is_marking(&self) -> bool {
        self.marking
    }

    /// The write barrier (an insertion barrier, Dijkstra): `raw`, a
    /// reference just stored into a heap object, is marked so that it is
    /// scanned in this cycle. Does nothing when not marking.
    pub fn shade(&mut self, raw: u64) {
        if self.marking {
            Marker { heap: self }.mark(raw);
        }
    }

    /// Does some collection work at a safepoint (when
    /// [`Heap::should_collect`]): starts a cycle, marks a little, or
    /// finishes the cycle. Without incremental marking, collects fully.
    /// `roots` must report every live reference (it is called when a
    /// cycle starts or ends).
    pub fn step(&mut self, roots: impl FnOnce(&mut Marker<'_>)) {
        if !self.config.incremental {
            self.collect(roots);
            return;
        }
        let start = std::time::Instant::now();
        if !self.marking {
            // Start: the last cycle's sweeping is completed, the roots are
            // marked; the program continues.
            self.finish_sweep();
            self.runs.fill(Run::default());
            self.marking = true;
            self.mark_start_bytes = self.stats.bytes_in_use;
            self.mark_last_bytes = self.stats.bytes_in_use;
            let mut marker = Marker { heap: self };
            roots(&mut marker);
        } else {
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
                self.finish(roots);
                self.stats.incremental_collections += 1;
            }
        }
        self.record_pause(start.elapsed());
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

    /// Runs a full stop-the-world collection (finishing the current
    /// incremental cycle, if any, and sweeping everything). `roots` must
    /// report every live reference by calling [`Marker::mark`].
    pub fn collect(&mut self, roots: impl FnOnce(&mut Marker<'_>)) {
        let start = std::time::Instant::now();
        self.finish_sweep();
        self.finish(roots);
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

    /// Marks from the roots (again, when a cycle is in progress: objects
    /// allocated since its start are white and reachable only from them,
    /// or through shaded stores), then sweeps.
    fn finish(&mut self, roots: impl FnOnce(&mut Marker<'_>)) {
        // The unused slots of the runs are freed by the sweep.
        self.runs.fill(Run::default());
        {
            let mut marker = Marker { heap: self };
            roots(&mut marker);
            marker.drain();
        }
        self.marking = false;
        self.finalize_unmarked();
        // Sweeping is lazy: the spans are swept as the allocator needs
        // them. The live data is what was marked.
        for list in self.partial.iter_mut().flatten() {
            list.clear();
        }
        for current in self.current.iter_mut().flatten() {
            *current = NO_SPAN;
        }
        self.unswept.clear();
        for (id, span) in self.spans.iter().enumerate() {
            if span.kind != SpanKind::Free {
                self.unswept.push(id as u32);
            }
        }
        let live = std::mem::take(&mut self.marked_bytes);
        self.stats.bytes_in_use = live;
        self.stats.collections += 1;
        self.stats.live_after_last_gc = live;
        let grown = live / 100 * self.config.gc_percent as usize;
        self.threshold = (live + grown).max(self.config.min_heap);
        let limit = self.config.memory_limit;
        if limit > 0 {
            // Collect earlier near the limit, but not continuously.
            self.threshold = self.threshold.min(limit.max(live + live / 8));
        }
    }

    /// Sweeps unswept spans until one of size class `class` has free
    /// slots; returns it.
    fn sweep_for(&mut self, class: usize, scan: bool) -> Option<u32> {
        let s = scan as usize;
        while let Some(id) = self.unswept.pop() {
            self.sweep_span(id);
            if let Some(found) = self.partial[s][class].pop() {
                return Some(found);
            }
        }
        None
    }

    /// Sweeps all remaining spans, then returns unused arenas.
    fn finish_sweep(&mut self) {
        if self.unswept.is_empty() {
            return;
        }
        while let Some(id) = self.unswept.pop() {
            self.sweep_span(id);
        }
        self.release_empty_arenas();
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
            if let Some(f) = self.finalizers[ty as usize] {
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
                let base = span.base_ptr();
                let size = span.obj_size as usize;
                let words = span.words as usize;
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
                    *m = 0;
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
                } else {
                    span.mark[0] = 0;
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
        span.words = 0;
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
            unsafe { (*header).page_span[p] = NO_SPAN };
        }
        self.free_span_slots.push(id);
    }

    /// Returns arenas without any span to the system, except those the heap
    /// is expected to need before the next collection (up to the collection
    /// threshold), which avoids unmapping and faulting in the same memory
    /// again every cycle.
    fn release_empty_arenas(&mut self) {
        let all_free = !1u128;
        let busy = self
            .arenas
            .iter()
            .filter(|a| a.huge || a.free_pages != all_free)
            .count();
        let mut keep = (self.threshold / ARENA_SIZE).saturating_sub(busy).max(1);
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
                #[cfg(feature = "compressed-ptrs")]
                self.cage.dealloc_arena(arena.base, arena.layout.size());
                #[cfg(not(feature = "compressed-ptrs"))]
                // SAFETY: allocated in `new_arena` with this layout; no span
                // refers to it any more.
                unsafe {
                    std::alloc::dealloc(arena.base.as_ptr(), arena.layout)
                };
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
        self.scavenge_free_pages();
    }

    /// Advises the OS that large contiguous runs of free pages inside retained
    /// arenas that remained unused across consecutive GC cycles are idle
    /// (reduces RSS for long-running services without thrashing hot churn pages).
    fn scavenge_free_pages(&mut self) {
        for arena in &mut self.arenas {
            if arena.huge {
                continue;
            }
            let candidates = arena.free_pages & arena.idle_free_pages & !arena.scavenged_pages;
            arena.idle_free_pages = arena.free_pages;
            if candidates == 0 {
                continue;
            }
            let mut p = 1usize;
            while p < PAGES_PER_ARENA {
                if (candidates >> p) & 1 == 0 {
                    p += 1;
                    continue;
                }
                let start = p;
                while p < PAGES_PER_ARENA && ((candidates >> p) & 1 != 0) {
                    p += 1;
                }
                let len = p - start;
                if len >= MIN_SCAVENGE_PAGES {
                    // SAFETY: `[start, start + len)` are free pages owned by
                    // this arena (page 0 is never included).
                    let ptr = unsafe { arena.base.as_ptr().add(start * PAGE_SIZE) };
                    advise_unused_pages(ptr, len * PAGE_SIZE);
                    let mask: u128 = if len == 128 { !0 } else { (1u128 << len) - 1 };
                    arena.scavenged_pages |= mask << start;
                }
            }
        }
    }
}

#[cfg(all(unix, not(miri)))]
fn advise_unused_pages(ptr: *mut u8, len: usize) {
    const MADV_DONTNEED: i32 = 4;
    extern "C" {
        fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
    }
    // SAFETY: `ptr..ptr+len` is a page-aligned range of free pages owned by the
    // heap.
    unsafe {
        let _ = madvise(ptr, len, MADV_DONTNEED);
    }
}

#[cfg(all(windows, not(miri)))]
fn advise_unused_pages(ptr: *mut u8, len: usize) {
    const MEM_RESET: u32 = 0x0008_0000;
    const PAGE_READWRITE: u32 = 0x04;
    extern "system" {
        fn VirtualAlloc(addr: *mut u8, size: usize, alloc_type: u32, protect: u32) -> *mut u8;
    }
    // SAFETY: `ptr..ptr+len` is a page-aligned range of committed free pages
    // owned by the heap; `MEM_RESET` does not decommit or affect later
    // `dealloc`.
    unsafe {
        let _ = VirtualAlloc(ptr, len, MEM_RESET, PAGE_READWRITE);
    }
}

#[cfg(any(miri, not(any(unix, windows))))]
fn advise_unused_pages(_ptr: *mut u8, _len: usize) {}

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
    #[inline(always)]
    pub fn mark(&mut self, raw: u64) {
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
        let bytes = if span.kind == SpanKind::Small {
            span.obj_size as usize
        } else {
            span.n_pages as usize * PAGE_SIZE
        };
        let scan = span.scan;
        self.heap.marked_bytes += bytes;
        if scan {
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
            work += self.scan(obj, true);
        }
        self.heap.mark_stack.is_empty() && self.heap.mark_chunks.is_empty()
    }

    fn drain(&mut self) {
        loop {
            if let Some(chunk) = self.heap.mark_chunks.pop() {
                self.scan_array_chunk(chunk.obj, chunk.next, false);
            } else if let Some(obj) = self.heap.mark_stack.pop() {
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
        match self.heap.types[header.type_id as usize] {
            Trace::Slots { start } => {
                let start = start as usize;
                for i in start_idx..end {
                    // SAFETY: the object holds `aux` pointer slots.
                    let v = unsafe { (base.add(start + i * 8) as *const u64).read() };
                    self.mark(v);
                }
            }
            Trace::CompressedSlots { start } => {
                let anchor = base as u64;
                let start = start as usize;
                for i in start_idx..end {
                    // SAFETY: the object holds `aux` 32-bit compressed pointer
                    // slots.
                    let c = unsafe { (base.add(start + i * 4) as *const u32).read() };
                    self.mark(decompress_ptr(anchor, c));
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
        match unsafe { self.heap.types.get_unchecked(header.type_id as usize) } {
            Trace::Leaf => 1,
            Trace::Fields(offsets) => {
                // Fast paths for 1- and 2-field objects (boxes, cons, binary tree nodes, arrays).
                match offsets.len() {
                    2 => {
                        let o0 = offsets[0] as usize;
                        let o1 = offsets[1] as usize;
                        let v0 = unsafe { (base.add(o0) as *const u64).read() };
                        let v1 = unsafe { (base.add(o1) as *const u64).read() };
                        self.mark(v0);
                        self.mark(v1);
                        1
                    }
                    1 => {
                        let o0 = offsets[0] as usize;
                        let v0 = unsafe { (base.add(o0) as *const u64).read() };
                        self.mark(v0);
                        1
                    }
                    len => {
                        // Use raw pointer + length rather than holding `&[u32]` across
                        // `&mut self` calls to `self.mark` (Stacked Borrows soundness).
                        let ptr = offsets.as_ptr();
                        for i in 0..len {
                            // SAFETY: `self.heap.types` entries are immutable once
                            // registered, and `i < len`.
                            let off = unsafe { ptr.add(i).read() };
                            // SAFETY: the type says a pointer lives here.
                            let v = unsafe { (base.add(off as usize) as *const u64).read() };
                            self.mark(v);
                        }
                        1 + len / SLOTS_PER_WORK
                    }
                }
            }
            Trace::Slots { .. } | Trace::CompressedSlots { .. } => {
                self.scan_array_chunk(obj, 0, chunked)
            }
            Trace::CompressedFields(offsets) => {
                let anchor = base as u64;
                match offsets.len() {
                    2 => {
                        let o0 = offsets[0] as usize;
                        let o1 = offsets[1] as usize;
                        let c0 = unsafe { (base.add(o0) as *const u32).read() };
                        let c1 = unsafe { (base.add(o1) as *const u32).read() };
                        self.mark(decompress_ptr(anchor, c0));
                        self.mark(decompress_ptr(anchor, c1));
                        1
                    }
                    1 => {
                        let o0 = offsets[0] as usize;
                        let c0 = unsafe { (base.add(o0) as *const u32).read() };
                        self.mark(decompress_ptr(anchor, c0));
                        1
                    }
                    len => {
                        let ptr = offsets.as_ptr();
                        for i in 0..len {
                            // SAFETY: `self.heap.types` entries are immutable once
                            // registered, and `i < len`.
                            let off = unsafe { ptr.add(i).read() };
                            // SAFETY: the type says a 32-bit compressed pointer lives
                            // here.
                            let c = unsafe { (base.add(off as usize) as *const u32).read() };
                            self.mark(decompress_ptr(anchor, c));
                        }
                        1 + len / SLOTS_PER_WORK
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
