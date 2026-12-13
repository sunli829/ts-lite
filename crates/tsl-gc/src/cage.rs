//! 4 GiB-aligned virtual address cage for pointer compression (M6.4e).
//!
//! Every arena of a [`crate::Heap`] is allocated inside one 4 GiB-aligned
//! virtual address reservation. Because `cage_base & 0xFFFF_FFFF == 0`, any
//! live heap object pointer `obj` carries the cage base in its upper 32 bits:
//! `cage_base == obj & !0xFFFF_FFFF`.
//!
//! Slot 0 (`[base, base + ARENA_SIZE)`) is permanently reserved so that small
//! sentinel values (`0` for `undefined`, `8` for `null`, everything below
//! [`crate::MIN_ADDRESS`]) can never collide with a compressed heap offset.

use std::ptr::NonNull;

use crate::ARENA_SIZE;

/// Total virtual address span of a pointer-compression cage (4 GiB).
pub const CAGE_SIZE: usize = 1usize << 32;

const CAGE_SLOTS: usize = CAGE_SIZE / ARENA_SIZE; // 4096
const BITMAP_WORDS: usize = CAGE_SLOTS / 64; // 64

/// Owns a 4 GiB-aligned virtual address reservation and hands out contiguous
/// runs of [`ARENA_SIZE`]-aligned committed arenas.
pub(crate) struct Cage {
    /// Original OS mapping pointer (differs from `base` on Windows because
    /// `VirtualFree(MEM_RELEASE)` requires the exact base returned by
    /// `VirtualAlloc`).
    raw_base: *mut u8,
    /// 4 GiB-aligned start of the usable cage.
    base: usize,
    /// Bit `s` is set iff arena slot `s` is currently in use. Slot 0 is
    /// permanently set.
    used: [u64; BITMAP_WORDS],
    /// Hint for the next slot search.
    cursor: usize,
}

// SAFETY: `Cage` owns its virtual memory reservation exclusively and is only
// moved with its `Heap`, never shared across threads.
unsafe impl Send for Cage {}

impl Cage {
    pub(crate) fn new() -> Self {
        let (raw_base, base) = os::reserve_cage();
        debug_assert_eq!(base & (CAGE_SIZE - 1), 0, "cage must be 4 GiB aligned");
        let mut used = [0u64; BITMAP_WORDS];
        // Reserve slot 0 so compressed offsets are always >= ARENA_SIZE (1 MiB)
        // and never collide with sentinel values (< MIN_ADDRESS).
        used[0] = 1;
        Self {
            raw_base,
            base,
            used,
            cursor: 1,
        }
    }

    /// Commits `size` bytes (rounded up to a multiple of [`ARENA_SIZE`]) inside
    /// the cage and returns their [`ARENA_SIZE`]-aligned base pointer.
    pub(crate) fn alloc_arena(&mut self, size: usize) -> NonNull<u8> {
        let n_slots = size.div_ceil(ARENA_SIZE);
        let slot = self
            .find_free_slots(n_slots)
            .expect("tsl-gc: compressed-ptrs 4 GiB heap cage exhausted");
        for s in slot..slot + n_slots {
            self.used[s / 64] |= 1u64 << (s % 64);
        }
        self.cursor = (slot + n_slots).min(CAGE_SLOTS - 1);
        let addr = self.base + slot * ARENA_SIZE;
        let bytes = n_slots * ARENA_SIZE;
        // SAFETY: `[addr, addr + bytes)` lies within our reserved cage.
        unsafe { os::commit(addr as *mut u8, bytes) };
        // SAFETY: `slot >= 1` and `base != 0`, so `addr != 0`.
        unsafe { NonNull::new_unchecked(addr as *mut u8) }
    }

    /// Decommits and returns `[ptr, ptr + size)` to the cage free bitmap.
    pub(crate) fn dealloc_arena(&mut self, ptr: NonNull<u8>, size: usize) {
        let addr = ptr.as_ptr() as usize;
        debug_assert!(addr >= self.base + ARENA_SIZE && addr < self.base + CAGE_SIZE);
        let slot = (addr - self.base) / ARENA_SIZE;
        let n_slots = size.div_ceil(ARENA_SIZE);
        let bytes = n_slots * ARENA_SIZE;
        // SAFETY: `[addr, addr + bytes)` was committed by `alloc_arena`.
        unsafe { os::decommit(ptr.as_ptr(), bytes) };
        for s in slot..slot + n_slots {
            self.used[s / 64] &= !(1u64 << (s % 64));
        }
        if slot < self.cursor {
            self.cursor = slot;
        }
    }

    fn find_free_slots(&self, n: usize) -> Option<usize> {
        if n == 0 || n >= CAGE_SLOTS {
            return None;
        }
        if let Some(s) = self.scan_range(self.cursor.max(1), CAGE_SLOTS, n) {
            return Some(s);
        }
        self.scan_range(1, (self.cursor + n).min(CAGE_SLOTS), n)
    }

    fn scan_range(&self, start: usize, end: usize, n: usize) -> Option<usize> {
        if n == 1 {
            let mut s = start;
            while s < end {
                let w = s / 64;
                let bit = s % 64;
                let free = (!self.used[w]) >> bit;
                if free != 0 {
                    let found = s + free.trailing_zeros() as usize;
                    if found < end {
                        return Some(found);
                    }
                    return None;
                }
                s = (w + 1) * 64;
            }
            return None;
        }
        let mut run_start = start;
        let mut run_len = 0;
        for s in start..end {
            if self.used[s / 64] & (1u64 << (s % 64)) == 0 {
                if run_len == 0 {
                    run_start = s;
                }
                run_len += 1;
                if run_len == n {
                    return Some(run_start);
                }
            } else {
                run_len = 0;
            }
        }
        None
    }
}

impl Drop for Cage {
    fn drop(&mut self) {
        // SAFETY: `raw_base` was returned by `os::reserve_cage`.
        unsafe { os::release_cage(self.raw_base) };
    }
}

#[cfg(windows)]
mod os {
    use super::CAGE_SIZE;

    const MEM_COMMIT: u32 = 0x0000_1000;
    const MEM_RESERVE: u32 = 0x0000_2000;
    const MEM_DECOMMIT: u32 = 0x0000_4000;
    const MEM_RELEASE: u32 = 0x0000_8000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_READWRITE: u32 = 0x04;

    extern "system" {
        fn VirtualAlloc(
            lp_address: *mut u8,
            dw_size: usize,
            fl_allocation_type: u32,
            fl_protect: u32,
        ) -> *mut u8;
        fn VirtualFree(lp_address: *mut u8, dw_size: usize, dw_free_type: u32) -> i32;
    }

    pub(super) fn reserve_cage() -> (*mut u8, usize) {
        // Reserve 8 GiB of address space (zero commit charge on 64-bit Windows)
        // so it is guaranteed to contain a 4 GiB-aligned 4 GiB window.
        let raw = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                CAGE_SIZE * 2,
                MEM_RESERVE,
                PAGE_NOACCESS,
            )
        };
        assert!(
            !raw.is_null(),
            "tsl-gc: VirtualAlloc failed to reserve 4 GiB compressed-ptrs cage"
        );
        let addr = raw as usize;
        let aligned = (addr + CAGE_SIZE - 1) & !(CAGE_SIZE - 1);
        (raw, aligned)
    }

    pub(super) unsafe fn commit(ptr: *mut u8, bytes: usize) {
        let res = unsafe { VirtualAlloc(ptr, bytes, MEM_COMMIT, PAGE_READWRITE) };
        assert!(
            !res.is_null(),
            "tsl-gc: VirtualAlloc failed to commit {bytes} bytes in cage"
        );
    }

    pub(super) unsafe fn decommit(ptr: *mut u8, bytes: usize) {
        let ok = unsafe { VirtualFree(ptr, bytes, MEM_DECOMMIT) };
        debug_assert_ne!(ok, 0, "VirtualFree(MEM_DECOMMIT) failed");
    }

    pub(super) unsafe fn release_cage(raw_base: *mut u8) {
        let ok = unsafe { VirtualFree(raw_base, 0, MEM_RELEASE) };
        debug_assert_ne!(ok, 0, "VirtualFree(MEM_RELEASE) failed");
    }
}

#[cfg(unix)]
mod os {
    use super::CAGE_SIZE;

    const PROT_NONE: i32 = 0;
    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 0x02;
    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const MAP_ANONYMOUS: i32 = 0x1000;
    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    const MAP_ANONYMOUS: i32 = 0x20;
    const MAP_FAILED: *mut u8 = usize::MAX as *mut u8;
    // On Darwin (macOS/iOS) `MADV_FREE` (5) releases physical backing pages for
    // anonymous memory; on Linux/Android `MADV_DONTNEED` (4) drops them immediately.
    #[cfg(target_vendor = "apple")]
    const MADV_RELEASE: i32 = 5;
    #[cfg(not(target_vendor = "apple"))]
    const MADV_RELEASE: i32 = 4;

    extern "C" {
        fn mmap(
            addr: *mut u8,
            len: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            offset: isize,
        ) -> *mut u8;
        fn munmap(addr: *mut u8, len: usize) -> i32;
        fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
        fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
    }

    pub(super) fn reserve_cage() -> (*mut u8, usize) {
        let total = CAGE_SIZE * 2;
        let raw = unsafe {
            mmap(
                std::ptr::null_mut(),
                total,
                PROT_NONE,
                MAP_PRIVATE | MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert!(
            raw != MAP_FAILED,
            "tsl-gc: mmap failed to reserve 4 GiB compressed-ptrs cage"
        );
        let addr = raw as usize;
        let aligned = (addr + CAGE_SIZE - 1) & !(CAGE_SIZE - 1);
        let head = aligned - addr;
        if head > 0 {
            unsafe { munmap(raw, head) };
        }
        let tail_start = aligned + CAGE_SIZE;
        let tail = (addr + total) - tail_start;
        if tail > 0 {
            unsafe { munmap(tail_start as *mut u8, tail) };
        }
        (aligned as *mut u8, aligned)
    }

    pub(super) unsafe fn commit(ptr: *mut u8, bytes: usize) {
        let rc = unsafe { mprotect(ptr, bytes, PROT_READ | PROT_WRITE) };
        assert_eq!(
            rc, 0,
            "tsl-gc: mprotect failed to commit {bytes} bytes in cage"
        );
    }

    pub(super) unsafe fn decommit(ptr: *mut u8, bytes: usize) {
        unsafe {
            madvise(ptr, bytes, MADV_RELEASE);
            mprotect(ptr, bytes, PROT_NONE);
        }
    }

    pub(super) unsafe fn release_cage(raw_base: *mut u8) {
        let rc = unsafe { munmap(raw_base, CAGE_SIZE) };
        debug_assert_eq!(rc, 0, "munmap failed");
    }
}
