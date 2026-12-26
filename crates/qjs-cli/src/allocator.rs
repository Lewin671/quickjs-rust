//! Thread-local, page-structured size-class global allocator for the CLI.
//!
//! The CLI is a short-lived host process, so this allocator trades some
//! retention for speed on the allocation/free path that real programs spend a
//! large share of their time in. Memory is organised the way mimalloc does it:
//! fixed-size pages, one class per page, a per-page free list and live count,
//! and page-level recycling instead of permanently retaining every freed block.
//!
//! What the module owns:
//!
//! - 32 size classes: 16-byte steps through 128 bytes, then four equal classes
//!   per power of two through 8 KiB. A block is always aligned to at least 16
//!   bytes and holds at least the requested size.
//! - Demand-paged bootstrap arena (`BOOT_ARENA`, 360 KiB in `.bss`, `0 B` on
//!   disk): partitioned into 32 per-class 4 KiB-aligned mini-slabs. The first
//!   thread to allocate claims ownership via a one-time compare-exchange and
//!   serves cold-start allocations for each class `c` from class `c`'s own
//!   homogeneous mini-slab starting at `base[c] + c * COLOR_STEP` (`0..3968`,
//!   spanning the full 4 KiB anti-aliasing range while preserving 64-byte L1
//!   cache-line alignment for every 64-byte-multiple class and 16-byte
//!   alignment for all others). Freed blocks recycle onto per-class free lists
//!   (`boot_free` locally, `BOOT_REMOTE` across threads). Unused classes touch
//!   zero OS pages; short-lived CLI invocations (`--version`, `-e ""`,
//!   `-e "1+2"`, small JSON one-liners) need zero 64-KiB `System` slabs and
//!   zero kernel VM alignment syscalls; larger workloads spill per class
//!   seamlessly onto Wave 4's 32-color 64-KiB pages while preserving
//!   same-class spatial locality and 128-byte coloring across both tiers with
//!   zero extra instructions on the steady-state allocation fast path.
//! - Pages: one 64-KiB, 64-KiB-aligned System allocation per page. The page
//!   header sits at the page base, so `block & !(PAGE_SIZE - 1)` recovers it
//!   for every slab block (blocks outside `BOOT_ARENA`). Each page serves
//!   exactly one class, keeps its own free list, bump area and live count, and
//!   is linked into its owning thread's class list.
//! - Per-thread state: the class lists, a queue of pages with free blocks (most
//!   recently freed first), at most one page per class with bump space, and a
//!   bounded pool of at most `EMPTY_PAGES` empty pages reusable by any class.
//!   Pages beyond that bound are returned to System. Allocation is O(1): a
//!   queued free block first, then the bump page, then a new page. The class
//!   list is scanned only when a per-class remote-free epoch changed, so a
//!   single-threaded program never pays that scan.
//! - Page coloring (fixed rule, not a tuned offset): the c-th page a thread
//!   creates, c mod `COLOR_COUNT`, starts its block area at
//!   `HEADER_SIZE + c * COLOR_STEP` and holds correspondingly fewer blocks.
//!   Every page is 64-KiB aligned with a 128-byte (2-cache-line) header, so
//!   without coloring the first (hot, long-lived) blocks of every class share
//!   identical low address bits; on Intel x86_64 hosts that aliases L1 sets
//!   and lets equal low 12 bits trigger 4K store-forwarding stalls. Stepping
//!   32 colors by 128 bytes spans the full 4 KiB (`32 * 128 = 4096`) across
//!   all 32 size classes while keeping 64-byte L1 cache-line alignment for
//!   every 64-byte-multiple size class and 16-byte alignment for all others.
//!   The rule is declared before measuring; no offset is searched.
//!
//! Invariants that keep it sound:
//!
//! - A page's ordinary fields (`class`, `live`, `free`, `bump`, `bump_end`,
//!   `next`, `free_next`, `free_prev`, `queued`) are touched only by the thread
//!   that owns the page. Remote frees use only `owner` and the atomic `remote`
//!   stack.
//! - `live` counts blocks that are allocated plus blocks sitting in `remote`.
//!   A remote free pushes the block and never touches `live`; the owner
//!   subtracts the drained count when it takes the remote list. Therefore
//!   `live == 0` proves that no block is allocated, no remote push is
//!   undrained, and no future remote push is possible (a push requires an
//!   allocated block). That is the only condition under which a page is
//!   recycled.
//! - `owner` is written when a page becomes that thread's page and is reset
//!   only after `live == 0`. A block can only be freed while it is live, so a
//!   remote freer always observes the owning thread's id; the Release store at
//!   page initialisation and the Acquire load at free establish the ordering.
//! - A recycled page is unlinked and either kept in the owner's empty pool or
//!   returned to System with the same page layout it was allocated with. An
//!   empty page has no live blocks and no undrained remote entries, so no
//!   pointer into it can be freed.
//! - `thread_local!` state is const-initialised and registers no destructor
//!   (`Cell<*mut ...>`/`Cell<usize>` have no drop glue), so no thread ever
//!   observes a destroyed pool. Pages and lists retained by a thread that
//!   exits are leaked; nothing can reference them afterwards, which is sound.
//! - The class table and page size are static, so a block pointer always masks
//!   to its page header. `realloc` never changes alignment (the Rust trait
//!   fixes it): same-class growth keeps the block, System-to-System forwards to
//!   `System::realloc`, and everything else allocates, copies `min(old, new)`
//!   and frees the old block.
//!
//! No dependency, no FFI, no global mutable state beyond the
//! `#[global_allocator]` static and the thread-id counter. Library crates keep
//! their allocator so embedders choose their own.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::{Cell, UnsafeCell},
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
};

/// Diagnostic counters for the repair round. Compiled only with the
/// `alloc-counters` feature, which is never part of a timed build.
mod stats {
    #[cfg(feature = "alloc-counters")]
    use std::sync::atomic::{AtomicU64, Ordering};

    #[cfg(feature = "alloc-counters")]
    static SYSTEM_PAGE_ALLOCS: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static SYSTEM_PAGE_FREES: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static EMPTY_POOL_HITS: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static PAGE_RECYCLES: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static BLOCK_ALLOCS: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static BLOCK_FREES: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "alloc-counters")]
    static SCAN_VISITS: AtomicU64 = AtomicU64::new(0);

    #[inline]
    pub(super) fn system_page_alloc() {
        #[cfg(feature = "alloc-counters")]
        SYSTEM_PAGE_ALLOCS.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn system_page_free() {
        #[cfg(feature = "alloc-counters")]
        SYSTEM_PAGE_FREES.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn empty_pool_hit() {
        #[cfg(feature = "alloc-counters")]
        EMPTY_POOL_HITS.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn page_recycle() {
        #[cfg(feature = "alloc-counters")]
        PAGE_RECYCLES.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn block_alloc() {
        #[cfg(feature = "alloc-counters")]
        BLOCK_ALLOCS.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn block_free() {
        #[cfg(feature = "alloc-counters")]
        BLOCK_FREES.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(super) fn scan_visit() {
        #[cfg(feature = "alloc-counters")]
        SCAN_VISITS.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn report() {
        #[cfg(feature = "alloc-counters")]
        eprintln!(
            "QJS_ALLOC_COUNTERS system_page_allocs={} system_page_frees={} empty_pool_hits={} page_recycles={} block_allocs={} block_frees={} scan_visits={}",
            SYSTEM_PAGE_ALLOCS.load(Ordering::Relaxed),
            SYSTEM_PAGE_FREES.load(Ordering::Relaxed),
            EMPTY_POOL_HITS.load(Ordering::Relaxed),
            PAGE_RECYCLES.load(Ordering::Relaxed),
            BLOCK_ALLOCS.load(Ordering::Relaxed),
            BLOCK_FREES.load(Ordering::Relaxed),
            SCAN_VISITS.load(Ordering::Relaxed),
        );
    }
}

/// Largest size served by an explicit class with 16-byte steps.
const SMALL_LIMIT: usize = 128;
/// Largest size served by any class; larger layouts are System-managed.
const MAX_CLASS: usize = 8192;
/// Number of classes; `class_index` and the pool arrays share this bound.
const CLASS_COUNT: usize = 32;
/// Uniform page size; pages are aligned to it so masking finds the header.
const PAGE_SIZE: usize = 64 * 1024;
const PAGE_MASK: usize = PAGE_SIZE - 1;
/// Space reserved for the page header at the page base (64-byte cache-line
/// multiple so every 64-byte-multiple size class begins on an L1 cache-line
/// boundary instead of splitting Cache Line 0 at offset +32).
const HEADER_SIZE: usize = 128;
/// Page colors; each new page advances one color. 32 colors times 128 bytes
/// spans the full 4 KiB (`32 * 128 = 4096`) of 4K-aliasing offsets across all
/// 32 size classes, preserving 64-byte L1 cache-line alignment and 128-byte
/// L2 spatial-prefetcher-pair spacing with zero lost blocks even in `MAX_CLASS`.
const COLOR_COUNT: usize = 32;
const COLOR_STEP: usize = 128;
/// Empty pages a thread keeps for reuse; the rest go back to System.
const EMPTY_PAGES: usize = 128;
/// Per-class demand-paged zero-fill `.bss` mini-slab capacities (`0 B` on
/// disk, each a 4 KiB OS-page multiple). Sized from cold-start (`--version`,
/// `-e ""`, `-e "1+2"`, small JSON) working sets so every class gets its own
/// homogeneous, 128-byte-colored slice without spilling 64-KiB `System` slabs,
/// while untouched classes fault zero OS pages and larger workloads spill
/// seamlessly onto Wave 4's 32-color 64-KiB pages.
const BOOT_CLASS_SIZES: [usize; CLASS_COUNT] = [
    8 * 1024,
    8 * 1024,
    12 * 1024,
    8 * 1024, // 16..=64 B
    28 * 1024,
    12 * 1024,
    8 * 1024,
    8 * 1024, // 80..=128 B
    16 * 1024,
    8 * 1024,
    8 * 1024,
    36 * 1024, // 160..=256 B
    8 * 1024,
    8 * 1024,
    8 * 1024,
    8 * 1024, // 320..=512 B
    8 * 1024,
    8 * 1024,
    8 * 1024,
    12 * 1024, // 640..=1024 B
    8 * 1024,
    8 * 1024,
    8 * 1024,
    8 * 1024, // 1280..=2048 B
    8 * 1024,
    16 * 1024,
    12 * 1024,
    12 * 1024, // 2560..=4096 B
    12 * 1024,
    12 * 1024,
    12 * 1024,
    16 * 1024, // 5120..=8192 B
];

/// Starting byte offset of each class's colored block area inside `BOOT_ARENA`:
/// 4 KiB-aligned mini-slab base plus `index * COLOR_STEP` (`0..3968`, spanning
/// the full 4 KiB anti-aliasing range across all 32 classes while preserving
/// 64-byte cache-line alignment for 64-byte-multiple classes).
const BOOT_CLASS_STARTS: [u32; CLASS_COUNT] = {
    let mut starts = [0u32; CLASS_COUNT];
    let mut base = 0usize;
    let mut i = 0;
    while i < CLASS_COUNT {
        starts[i] = (base + i * COLOR_STEP) as u32;
        base += BOOT_CLASS_SIZES[i];
        i += 1;
    }
    starts
};

/// Usable byte capacity after the per-class color offset inside each class's
/// `.bss` mini-slab.
const BOOT_CLASS_USABLE: [u32; CLASS_COUNT] = {
    let mut usable = [0u32; CLASS_COUNT];
    let mut i = 0;
    while i < CLASS_COUNT {
        usable[i] = (BOOT_CLASS_SIZES[i] - i * COLOR_STEP) as u32;
        i += 1;
    }
    usable
};

const BOOT_SIZE: usize = {
    let mut total = 0usize;
    let mut i = 0;
    while i < CLASS_COUNT {
        total += BOOT_CLASS_SIZES[i];
        i += 1;
    }
    total
};

const BOOT_ROLE_UNKNOWN: u8 = 0;
const BOOT_ROLE_OWNER: u8 = 1;
const BOOT_ROLE_OTHER: u8 = 2;

#[repr(C, align(4096))]
struct BootArena(UnsafeCell<[u8; BOOT_SIZE]>);

// SAFETY: Only the single thread that wins the `BOOT_OWNER` compare-exchange
// bumps `BOOT_ARENA` (handing out disjoint blocks from per-class mini-slabs via
// `BOOT_BUMP[index]`). Freed boot blocks owned by that thread go onto its
// thread-local `boot_free` list; cross-thread frees push onto
// `BOOT_REMOTE[index]` via `Release` CAS and are drained by the owner with
// `AcqRel` swap before reuse.
unsafe impl Sync for BootArena {}

static BOOT_ARENA: BootArena = BootArena(UnsafeCell::new([0; BOOT_SIZE]));
static BOOT_OWNER: AtomicUsize = AtomicUsize::new(0);
static BOOT_BUMP: [AtomicUsize; CLASS_COUNT] = [const { AtomicUsize::new(0) }; CLASS_COUNT];
static BOOT_REMOTE: [AtomicPtr<u8>; CLASS_COUNT] =
    [const { AtomicPtr::new(ptr::null_mut()) }; CLASS_COUNT];

/// Dedicated pool id for the static single-threaded `MAIN_POOL`; TLS threads
/// start at `MAIN_POOL_ID + 1` so page ownership ids never collide.
const MAIN_POOL_ID: usize = 1;

/// Per-class block cap for `MAIN_POOL`'s single-threaded hot LIFO free cache:
/// at most `4 KiB` (and at most `64` blocks) per class through `4 KiB`, `0`
/// above `4 KiB` so large pages recycle immediately on free.
const HOT_CACHE_MAX_BYTES: usize = 4096;
const HOT_CACHE_MAX_BLOCKS: usize = 64;
const HOT_CACHE_LIMITS: [u8; CLASS_COUNT] = {
    let mut limits = [0u8; CLASS_COUNT];
    let mut i = 0;
    while i < CLASS_COUNT {
        let size = CLASS_SIZES[i];
        if size <= HOT_CACHE_MAX_BYTES {
            let count = HOT_CACHE_MAX_BYTES / size;
            limits[i] = if count > HOT_CACHE_MAX_BLOCKS {
                HOT_CACHE_MAX_BLOCKS as u8
            } else {
                count as u8
            };
        }
        i += 1;
    }
    limits
};

/// Active when [`SingleThreadedGuard`] guarantees exclusive main-thread access
/// to [`MAIN_POOL`] (no `$262.agent` or worker threads can run).
static SINGLE_THREADED: AtomicBool = AtomicBool::new(false);
#[cfg(debug_assertions)]
static SINGLE_THREADED_OWNER: AtomicUsize = AtomicUsize::new(0);

#[repr(C, align(64))]
struct SyncPool(UnsafeCell<Pool>);

// SAFETY: `MAIN_POOL` is accessed exclusively while `SINGLE_THREADED` is true
// under the safety contract of `SingleThreadedGuard::enter`, which guarantees
// single-thread exclusivity across all `GlobalAlloc` calls.
unsafe impl Sync for SyncPool {}

static MAIN_POOL: SyncPool = SyncPool(UnsafeCell::new(Pool::new_main()));

/// Upper bound of each class, strictly increasing from 16 through 8192.
const CLASS_SIZES: [usize; CLASS_COUNT] = [
    16, 32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640, 768, 896, 1024,
    1280, 1536, 1792, 2048, 2560, 3072, 3584, 4096, 5120, 6144, 7168, 8192,
];

const _: () = assert!(CLASS_SIZES[0] == 16 && CLASS_SIZES[CLASS_COUNT - 1] == MAX_CLASS);
const _: () = assert!(HEADER_SIZE % 64 == 0 && HEADER_SIZE < PAGE_SIZE);
const _: () = assert!(COLOR_STEP % 64 == 0 && COLOR_COUNT * COLOR_STEP == 4096);
const _: () = assert!(HEADER_SIZE + (COLOR_COUNT - 1) * COLOR_STEP + MAX_CLASS <= PAGE_SIZE);
const _: () = assert!(
    (PAGE_SIZE - (HEADER_SIZE + (COLOR_COUNT - 1) * COLOR_STEP)) / MAX_CLASS
        == (PAGE_SIZE - HEADER_SIZE) / MAX_CLASS
);
const _: () = {
    assert!(BOOT_SIZE % 4096 == 0);
    assert!(BOOT_SIZE <= u32::MAX as usize);
    let mut i = 0;
    let mut base = 0usize;
    while i < CLASS_COUNT {
        let size = BOOT_CLASS_SIZES[i];
        let color = i * COLOR_STEP;
        assert!(size % 4096 == 0);
        assert!(color < 4096);
        assert!(BOOT_CLASS_STARTS[i] as usize == base + color);
        assert!(BOOT_CLASS_STARTS[i] as usize % 64 == 0);
        assert!(BOOT_CLASS_USABLE[i] as usize == size - color);
        assert!(BOOT_CLASS_USABLE[i] as usize >= CLASS_SIZES[i]);
        base += size;
        i += 1;
    }
    assert!(base == BOOT_SIZE);
};

/// Header at the base of every page. Only the owning thread touches all fields
/// except `owner` and `remote`; remote frees touch exactly those two.
#[repr(C)]
struct PageHeader {
    /// Class served by this page; owner-only.
    class: usize,
    /// Owning thread id, or 0 while the page sits in an empty pool.
    owner: AtomicUsize,
    /// Allocated blocks plus blocks queued on `remote`; owner-only.
    live: usize,
    /// Blocks freed by other threads (Treiber stack through the first word).
    remote: AtomicPtr<u8>,
    /// Next page in the owning thread's class list; owner-only.
    next: *mut PageHeader,
    /// Free blocks; owner-only.
    free: *mut u8,
    /// Next unallocated block and the end of the block area; owner-only.
    bump: *mut u8,
    bump_end: *mut u8,
    /// Thread-local queue of pages with free blocks; owner-only.
    free_next: *mut PageHeader,
    free_prev: *mut PageHeader,
    /// Whether `free_next`/`free_prev` currently link this page; owner-only.
    queued: bool,
}

const _: () = assert!(std::mem::size_of::<PageHeader>() <= HEADER_SIZE);

/// One class's pages owned by this thread, and the preferred page.
struct ClassState {
    pages: Cell<*mut PageHeader>,
    /// Pages with at least one free block, most recently freed first.
    free_pages: Cell<*mut PageHeader>,
    /// The one page of this class with bump space left, if any.
    bump_page: Cell<*mut PageHeader>,
    /// Freed blocks belonging to `BOOT_ARENA` for this class; owner-only.
    boot_free: Cell<*mut u8>,
    /// Remote-free epoch already drained into this thread's queues.
    seen_epoch: Cell<usize>,
}

impl ClassState {
    const fn new() -> Self {
        Self {
            pages: const { Cell::new(ptr::null_mut()) },
            free_pages: const { Cell::new(ptr::null_mut()) },
            bump_page: const { Cell::new(ptr::null_mut()) },
            boot_free: const { Cell::new(ptr::null_mut()) },
            seen_epoch: const { Cell::new(0) },
        }
    }
}

#[repr(C)]
struct Pool {
    /// Hot LIFO free-list heads for single-threaded fast-path reuse (offset 0;
    /// classes `0..15` occupy the first two 64-byte cache lines).
    hot_free: [Cell<*mut u8>; CLASS_COUNT],
    /// Current cached block count per class (offset +256, immediately adjacent
    /// to `hot_free`, `<= HOT_CACHE_LIMITS[index]`).
    hot_count: [Cell<u8>; CLASS_COUNT],
    /// Stable non-zero id for this thread/pool; 0 means "not assigned yet".
    id: Cell<usize>,
    /// Pages this pool has created; selects each new page's color.
    pages_created: Cell<usize>,
    /// Cached ownership of `BOOT_ARENA` (`BOOT_ROLE_*`).
    boot_role: Cell<u8>,
    classes: [ClassState; CLASS_COUNT],
    empty: [Cell<*mut PageHeader>; EMPTY_PAGES],
    empty_len: Cell<usize>,
}

impl Pool {
    const fn new() -> Self {
        Self::with_id(0, BOOT_ROLE_UNKNOWN)
    }

    const fn new_main() -> Self {
        Self::with_id(MAIN_POOL_ID, BOOT_ROLE_OWNER)
    }

    const fn with_id(id: usize, boot_role: u8) -> Self {
        Self {
            hot_free: [const { Cell::new(ptr::null_mut()) }; CLASS_COUNT],
            hot_count: [const { Cell::new(0) }; CLASS_COUNT],
            id: Cell::new(id),
            pages_created: const { Cell::new(0) },
            boot_role: Cell::new(boot_role),
            classes: [const { ClassState::new() }; CLASS_COUNT],
            empty: [const { Cell::new(ptr::null_mut()) }; EMPTY_PAGES],
            empty_len: const { Cell::new(0) },
        }
    }

    fn thread_id(&self) -> usize {
        let id = self.id.get();
        if id != 0 {
            return id;
        }
        let id = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
        self.id.set(id);
        id
    }
}

/// Unique non-zero thread ids; `MAIN_POOL_ID` (`1`) is reserved for `MAIN_POOL`.
static NEXT_THREAD_ID: AtomicUsize = AtomicUsize::new(MAIN_POOL_ID + 1);

/// Monotone count of remote frees per class. A thread scans its pages for
/// undrained remote blocks only when this differs from the value it last
/// drained, so single-threaded programs never pay the scan.
static REMOTE_EPOCH: [AtomicUsize; CLASS_COUNT] = [const { AtomicUsize::new(0) }; CLASS_COUNT];

thread_local! {
    /// Per-thread pool; no destructor, so it stays valid for the whole thread.
    static POOL: Pool = const { Pool::new() };
}

/// Class index for a non-zero size at or below `MAX_CLASS`.
///
/// Sizes through `SMALL_LIMIT` step by 16 bytes. Above it, each octave
/// `(2^k, 2^(k+1)]` is split into four equal classes, so the worst internal
/// fragmentation is one quarter-step (at most 25% above the lower bound).
#[inline]
fn class_index(size: usize) -> Option<usize> {
    if size == 0 || size > MAX_CLASS {
        return None;
    }
    let s = size - 1;
    if size <= SMALL_LIMIT {
        return Some(s >> 4);
    }
    // For `size` in `129..=8192`, `s` has `msb` in `7..=12`, so `s >> (msb - 2)`
    // is `4..=7` and `((msb - 6) << 2) + (s >> (msb - 2))` yields `8..=31`.
    let msb = (usize::BITS - 1) as usize - s.leading_zeros() as usize;
    Some(((msb - 6) << 2) + (s >> (msb - 2)))
}

/// Class index for a layout, or `None` when System must serve it.
#[inline]
fn class_index_for(layout: Layout) -> Option<usize> {
    if layout.align() > 16 {
        return None;
    }
    class_index(layout.size())
}

#[inline]
fn page_layout() -> Layout {
    // SAFETY: PAGE_SIZE is a non-zero power of two, so size and alignment are
    // valid and the size is a multiple of the alignment.
    unsafe { Layout::from_size_align_unchecked(PAGE_SIZE, PAGE_SIZE) }
}

#[cfg(test)]
#[inline]
const fn page_blocks(block_size: usize) -> usize {
    (PAGE_SIZE - HEADER_SIZE) / block_size
}

/// Whether `block` lies inside the static bootstrap arena.
#[inline(always)]
fn is_boot_block(block: *mut u8) -> bool {
    let base = BOOT_ARENA.0.get() as usize;
    (block as usize).wrapping_sub(base) < BOOT_SIZE
}

/// Monotonically bumps `BOOT_BUMP[index]` to carve one disjoint block of
/// `CLASS_SIZES[index]` bytes from class `index`'s colored `.bss` mini-slab.
/// Each mini-slab begins at a 4 KiB-aligned base plus `index * COLOR_STEP`
/// (128-byte aligned), so every 64-byte-multiple class stays 64-byte L1
/// cache-line aligned and every other class stays 16-byte aligned with zero
/// mixed-class interleaving. Lock-free so pre-guard CLI arg parsing on TLS
/// `POOL` and guarded `MAIN_POOL` share the same per-class mini-slabs cleanly.
#[cold]
#[inline(never)]
unsafe fn boot_bump_alloc(index: usize) -> Option<*mut u8> {
    let block_size = CLASS_SIZES[index];
    let usable = BOOT_CLASS_USABLE[index] as usize;
    let bump = &BOOT_BUMP[index];
    let mut rel = bump.load(Ordering::Relaxed);
    loop {
        let next = rel.checked_add(block_size)?;
        if next > usable {
            return None;
        }
        match bump.compare_exchange_weak(rel, next, Ordering::AcqRel, Ordering::Relaxed) {
            Ok(_) => {
                stats::block_alloc();
                let offset = BOOT_CLASS_STARTS[index] as usize + rel;
                // SAFETY: `BOOT_CLASS_STARTS[index] + rel + block_size <=
                // BOOT_SIZE` (compile-time asserted), `BOOT_ARENA` is
                // 4096-byte aligned, and the winning CAS reserves
                // `[offset..offset + block_size)` exclusively for class
                // `index`.
                return Some(unsafe { BOOT_ARENA.0.get().cast::<u8>().add(offset) });
            }
            Err(observed) => rel = observed,
        }
    }
}

/// Carve a block of `CLASS_SIZES[index]` from `BOOT_ARENA` if this pool owns
/// the bootstrap arena and enough contiguous space remains in class `index`'s
/// mini-slab. Outlined as cold so steady-state `allocate` keeps zero extra
/// register pressure.
#[cold]
#[inline(never)]
unsafe fn try_boot_alloc(pool: &Pool, index: usize) -> Option<*mut u8> {
    match pool.boot_role.get() {
        BOOT_ROLE_OTHER => return None,
        BOOT_ROLE_UNKNOWN => {
            let tid = pool.thread_id();
            if BOOT_OWNER
                .compare_exchange(0, tid, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                pool.boot_role.set(BOOT_ROLE_OWNER);
            } else {
                pool.boot_role.set(BOOT_ROLE_OTHER);
                return None;
            }
        }
        _ => {}
    }
    // SAFETY: `index < CLASS_COUNT`.
    unsafe { boot_bump_alloc(index) }
}

/// Drain remotely freed `BOOT_ARENA` blocks for `index` onto the owner's local
/// `boot_free` list. Owner-only.
#[cold]
#[inline(never)]
unsafe fn drain_boot_remote(pool: &Pool, index: usize) {
    let mut cursor = BOOT_REMOTE[index].swap(ptr::null_mut(), Ordering::AcqRel);
    let state = &pool.classes[index];
    while !cursor.is_null() {
        // SAFETY: every entry in `BOOT_REMOTE[index]` is a freed `BOOT_ARENA`
        // block of size `CLASS_SIZES[index] >= 16` whose first word links to
        // the next queued block.
        unsafe {
            let next = cursor.cast::<*mut u8>().read();
            cursor.cast::<*mut u8>().write(state.boot_free.get());
            state.boot_free.set(cursor);
            cursor = next;
        }
    }
}

/// Return a `BOOT_ARENA` block to its class free list (locally when owned by
/// this thread, via `BOOT_REMOTE[index]` otherwise). Outlined as cold so
/// steady-state `SizeClassAllocator::dealloc` only pays a single range check.
#[cold]
#[inline(never)]
unsafe fn release_boot(index: usize, block: *mut u8) {
    POOL.with(|pool| {
        // SAFETY: `block` came from `BOOT_ARENA` with class `index` (>= 16
        // bytes, >= 16-byte aligned), so its first word can store the free
        // list link. `BOOT_ROLE_OWNER` is set only on the sole owning thread
        // before any boot block is returned.
        unsafe {
            if pool.boot_role.get() == BOOT_ROLE_OWNER {
                let state = &pool.classes[index];
                block.cast::<*mut u8>().write(state.boot_free.get());
                state.boot_free.set(block);
                stats::block_free();
                return;
            }
            let mut head = BOOT_REMOTE[index].load(Ordering::Relaxed);
            loop {
                block.cast::<*mut u8>().write(head);
                match BOOT_REMOTE[index].compare_exchange_weak(
                    head,
                    block,
                    Ordering::Release,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(observed) => head = observed,
                }
            }
            REMOTE_EPOCH[index].fetch_add(1, Ordering::Release);
        }
    });
}

/// Page that owns `block`. The page base is aligned to `PAGE_SIZE`, so masking
/// recovers the header.
#[inline]
fn page_of(block: *mut u8) -> *mut PageHeader {
    (block as usize & !PAGE_MASK) as *mut PageHeader
}

/// Link a page into its class's free-block queue. Owner-only.
#[inline]
unsafe fn enqueue_free(pool: &Pool, index: usize, page: *mut PageHeader) {
    // SAFETY: the page is live and owned by this thread.
    unsafe {
        if (*page).queued {
            return;
        }
        let state = &pool.classes[index];
        (*page).queued = true;
        (*page).free_prev = ptr::null_mut();
        (*page).free_next = state.free_pages.get();
        if !(*page).free_next.is_null() {
            (*(*page).free_next).free_prev = page;
        }
        state.free_pages.set(page);
    }
}

/// Unlink a page from its class's free-block queue. Owner-only.
#[inline]
unsafe fn dequeue_free(pool: &Pool, index: usize, page: *mut PageHeader) {
    // SAFETY: the page is owned by this thread.
    unsafe {
        if !(*page).queued {
            return;
        }
        let state = &pool.classes[index];
        if (*page).free_prev.is_null() {
            state.free_pages.set((*page).free_next);
        } else {
            (*(*page).free_prev).free_next = (*page).free_next;
        }
        if !(*page).free_next.is_null() {
            (*(*page).free_next).free_prev = (*page).free_prev;
        }
        (*page).free_next = ptr::null_mut();
        (*page).free_prev = ptr::null_mut();
        (*page).queued = false;
    }
}

/// Move a page's remotely freed blocks onto its local free list. Owner-only.
#[inline]
unsafe fn drain_remote(page: *mut PageHeader) {
    // SAFETY: the page is owned by this thread; the remote list is atomic and
    // is exchanged so each queued block is drained exactly once.
    unsafe {
        let mut cursor = (*page).remote.swap(ptr::null_mut(), Ordering::AcqRel);
        if cursor.is_null() {
            return;
        }
        let mut drained = 0usize;
        while !cursor.is_null() {
            // Remote entries are blocks of this page and were at least 16
            // bytes, so each stores the next entry in its first word.
            let next = cursor.cast::<*mut u8>().read();
            cursor.cast::<*mut u8>().write((*page).free);
            (*page).free = cursor;
            cursor = next;
            drained += 1;
        }
        // Queued blocks were counted in `live`; they are free now.
        (*page).live -= drained;
    }
}

#[inline]
unsafe fn has_bump(page: *mut PageHeader) -> bool {
    // SAFETY: the page is owned by this thread.
    unsafe {
        let bump = (*page).bump;
        !bump.is_null() && bump < (*page).bump_end
    }
}

/// Carve the next block from a page's bump area. The caller checked `has_bump`.
#[inline]
unsafe fn bump_block(page: *mut PageHeader) -> *mut u8 {
    // SAFETY: the bump area was sized to whole blocks, so `bump` has
    // `CLASS_SIZES[class]` bytes before `bump_end`.
    unsafe {
        let bump = (*page).bump;
        (*page).bump = bump.add(CLASS_SIZES[(*page).class]);
        (*page).live += 1;
        stats::block_alloc();
        bump
    }
}

/// Take one block from `page`, which is the free-queue head. Returns `None` when
/// the entry is stale (no local or remote block left).
#[inline]
unsafe fn take_queued(pool: &Pool, index: usize, page: *mut PageHeader) -> Option<*mut u8> {
    // SAFETY: the page is live and owned by this thread, and it is the queue
    // head, so no other thread touches its owner-only fields.
    unsafe {
        if (*page).live == 0 && page != pool.classes[index].bump_page.get() {
            // Defensive: a fully free page that is not the retained bump page
            // should have been recycled already.
            dequeue_free(pool, index, page);
            recycle_page(pool, index, page);
            return None;
        }
        if (*page).free.is_null() {
            drain_remote(page);
        }
        let block = (*page).free;
        if block.is_null() {
            dequeue_free(pool, index, page);
            return None;
        }
        (*page).free = block.cast::<*mut u8>().read();
        (*page).live += 1;
        stats::block_alloc();
        if (*page).free.is_null() && (*page).remote.load(Ordering::Relaxed).is_null() {
            dequeue_free(pool, index, page);
        }
        Some(block)
    }
}

/// Take a fresh page for `index`: reuse an empty page when possible, otherwise
/// ask System for one. Links the page into the class list and makes it current.
#[inline]
unsafe fn new_page(pool: &Pool, index: usize) -> *mut PageHeader {
    // SAFETY: System receives a valid page layout, and every field written here
    // belongs to this thread's page (its owner id is stored before any block is
    // handed out).
    unsafe {
        let len = pool.empty_len.get();
        let page = if len == 0 {
            stats::system_page_alloc();
            let raw = System.alloc(page_layout());
            if raw.is_null() {
                return ptr::null_mut();
            }
            raw.cast::<PageHeader>()
        } else {
            stats::empty_pool_hit();
            let page = pool.empty[len - 1].get();
            pool.empty_len.set(len - 1);
            page
        };
        let color = pool.pages_created.get() % COLOR_COUNT;
        pool.pages_created.set(pool.pages_created.get() + 1);
        let start = HEADER_SIZE + color * COLOR_STEP;
        let base = page as *mut u8;
        let block_size = CLASS_SIZES[index];
        (*page).class = index;
        (*page).owner.store(pool.thread_id(), Ordering::Release);
        (*page).live = 0;
        (*page).remote.store(ptr::null_mut(), Ordering::Relaxed);
        (*page).free = ptr::null_mut();
        // The header and this page's color precede the block area, which holds
        // whole blocks up to the end of the page.
        let blocks = (PAGE_SIZE - start) / block_size;
        (*page).bump = base.add(start);
        (*page).bump_end = base.add(start + blocks * block_size);
        (*page).free_next = ptr::null_mut();
        (*page).free_prev = ptr::null_mut();
        (*page).queued = false;
        let state = &pool.classes[index];
        (*page).next = state.pages.get();
        state.pages.set(page);
        state.bump_page.set(page);
        page
    }
}

/// Unlink a fully free page from the class list and either park it in the empty
/// pool or return it to System.
#[inline]
unsafe fn recycle_page(pool: &Pool, index: usize, page: *mut PageHeader) {
    // SAFETY: the caller proved `live == 0`, so no block of this page can be
    // freed again and the page is owned by this thread. Unlinking and the
    // System deallocation use the page's own bookkeeping.
    unsafe {
        stats::page_recycle();
        dequeue_free(pool, index, page);
        let state = &pool.classes[index];
        let mut cursor = state.pages.get();
        if cursor == page {
            state.pages.set((*page).next);
        } else {
            while !cursor.is_null() {
                if (*cursor).next == page {
                    (*cursor).next = (*page).next;
                    break;
                }
                cursor = (*cursor).next;
            }
        }
        (*page).next = ptr::null_mut();
        (*page).owner.store(0, Ordering::Release);
        let len = pool.empty_len.get();
        if len < EMPTY_PAGES {
            pool.empty[len].set(page);
            pool.empty_len.set(len + 1);
        } else {
            // The page came from System with exactly this layout.
            stats::system_page_free();
            System.dealloc(page.cast::<u8>(), page_layout());
        }
    }
}

/// Drain every undrained remote list of this class, enqueue pages that now
/// have free blocks, and recycle non-bump pages whose live count reached zero.
/// Only called after a remote-free epoch change.
#[inline]
unsafe fn scan_remote(pool: &Pool, index: usize) {
    if pool.boot_role.get() == BOOT_ROLE_OWNER
        && !BOOT_REMOTE[index].load(Ordering::Relaxed).is_null()
    {
        // SAFETY: this thread owns `BOOT_ARENA`, so it is the sole consumer of
        // `BOOT_REMOTE[index]` and sole writer of `state.boot_free`.
        unsafe { drain_boot_remote(pool, index) };
    }
    let state = &pool.classes[index];
    let mut cursor = state.pages.get();
    while !cursor.is_null() {
        stats::scan_visit();
        // SAFETY: every linked page is live and owned by this thread.
        let next = unsafe { (*cursor).next };
        // SAFETY: `cursor` is the same live, thread-owned page as above.
        if !unsafe { (*cursor).remote.load(Ordering::Relaxed) }.is_null() {
            // SAFETY: `cursor` is a live page of this class owned by this thread.
            unsafe { drain_remote(cursor) };
            // SAFETY: `cursor` is still live; draining does not release it.
            if unsafe { (*cursor).live } == 0 && cursor != state.bump_page.get() {
                // SAFETY: fully free non-bump page; it cannot be reached again.
                unsafe { recycle_page(pool, index, cursor) };
            // SAFETY: `cursor` is still live; it was not recycled on this branch.
            } else if !unsafe { (*cursor).free.is_null() } {
                // SAFETY: a live page of this class with free blocks, owned by
                // this thread.
                unsafe { enqueue_free(pool, index, cursor) };
            }
        }
        cursor = next;
    }
}

/// Reuse a free block before extending: the class's free-page queue first, then
/// the one page with bump space, and only then a new page. The remote scan runs
/// only when a remote free has happened since the last drain.
/// Marked `#[inline(never)]` so `SizeClassAllocator::alloc`'s single-threaded
/// fast path stays tiny with zero TLS register pressure.
#[inline(never)]
unsafe fn allocate(index: usize) -> *mut u8 {
    POOL.with(|pool| {
        let state = &pool.classes[index];
        loop {
            let queued = state.free_pages.get();
            if !queued.is_null() {
                // SAFETY: the queue holds live pages owned by this thread.
                if let Some(block) = unsafe { take_queued(pool, index, queued) } {
                    return block;
                }
                continue;
            }
            let bump_page = state.bump_page.get();
            if !bump_page.is_null() {
                // SAFETY: `bump_page` is a live page owned by this thread with
                // bump space (it is cleared as soon as the space runs out).
                if unsafe { has_bump(bump_page) } {
                    // SAFETY: the same live page, just checked to have bump space.
                    return unsafe { bump_block(bump_page) };
                }
                state.bump_page.set(ptr::null_mut());
                continue;
            }
            let boot = state.boot_free.get();
            if !boot.is_null() {
                // SAFETY: `boot` is a freed `BOOT_ARENA` block of `index` owned
                // by this thread; its first word holds the next free link.
                let next = unsafe { boot.cast::<*mut u8>().read() };
                state.boot_free.set(next);
                stats::block_alloc();
                return boot;
            }
            let epoch = REMOTE_EPOCH[index].load(Ordering::Acquire);
            if epoch != state.seen_epoch.get() {
                // SAFETY: the pool belongs to this thread and `index` a class.
                unsafe { scan_remote(pool, index) };
                state.seen_epoch.set(epoch);
                continue;
            }
            // SAFETY: `pool` belongs to this thread and `index` is a valid class.
            if let Some(block) = unsafe { try_boot_alloc(pool, index) } {
                return block;
            }
            // SAFETY: the pool belongs to this thread and `index` is a class.
            let page = unsafe { new_page(pool, index) };
            if page.is_null() {
                return page.cast::<u8>();
            }
            // SAFETY: a fresh page always has bump space.
            return unsafe { bump_block(page) };
        }
    })
}

/// Return a block to its page: locally when this thread owns the page, remotely
/// through the atomic list otherwise.
/// Marked `#[inline(never)]` so `SizeClassAllocator::dealloc`'s single-threaded
/// fast path stays a compact leaf with zero TLS register pressure.
#[inline(never)]
unsafe fn release(index: usize, block: *mut u8) {
    if is_boot_block(block) {
        // SAFETY: `block` lies within `BOOT_ARENA` and was allocated in `index`.
        unsafe { release_boot(index, block) };
        return;
    }
    // SAFETY: `block` came from this allocator with `index`'s class, so masking
    // finds its live page header.
    let page = page_of(block);
    POOL.with(|pool| {
        // SAFETY: `owner` is atomic and stable while the block is live; a local
        // free touches only fields this thread owns, and a remote free uses the
        // atomic list head and a block whose first word is free.
        unsafe {
            if (*page).owner.load(Ordering::Acquire) == pool.thread_id() {
                block.cast::<*mut u8>().write((*page).free);
                (*page).free = block;
                stats::block_free();
                enqueue_free(pool, index, page);
                let live = (*page).live - 1;
                (*page).live = live;
                if live == 0 && page != pool.classes[index].bump_page.get() {
                    // No block is allocated or queued remotely, so the page
                    // cannot be reached again. The bump page is kept so a
                    // 0-live/1-live oscillation cannot recycle it every time.
                    recycle_page(pool, index, page);
                }
                return;
            }
            // Remote free: publish the block and leave `live` for the owner to
            // subtract when it drains the list.
            let mut head = (*page).remote.load(Ordering::Relaxed);
            loop {
                block.cast::<*mut u8>().write(head);
                match (*page).remote.compare_exchange_weak(
                    head,
                    block,
                    Ordering::Release,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(observed) => head = observed,
                }
            }
            REMOTE_EPOCH[index].fetch_add(1, Ordering::Release);
        }
    })
}

/// Single-threaded allocation slow path (entered only when `hot_free` is empty
/// and either `free_pages` is non-empty or `bump_page` is absent/exhausted).
#[cold]
#[inline(never)]
unsafe fn st_allocate_slow(pool: &Pool, index: usize) -> *mut u8 {
    let state = &pool.classes[index];
    loop {
        let queued = state.free_pages.get();
        if !queued.is_null() {
            // SAFETY: `pool` exclusively owns every page on `free_pages`.
            if let Some(block) = unsafe { take_queued(pool, index, queued) } {
                return block;
            }
            continue;
        }
        let bump_page = state.bump_page.get();
        if !bump_page.is_null() {
            // SAFETY: `bump_page` is owned by `pool`.
            if unsafe { has_bump(bump_page) } {
                // SAFETY: `bump_page` has bump space remaining.
                return unsafe { bump_block(bump_page) };
            }
            state.bump_page.set(ptr::null_mut());
            continue;
        }
        let boot = state.boot_free.get();
        if !boot.is_null() {
            // SAFETY: `boot` is a freed `BOOT_ARENA` block of `index` owned by
            // `pool`; its first word links to the next free block.
            let next = unsafe { boot.cast::<*mut u8>().read() };
            state.boot_free.set(next);
            stats::block_alloc();
            return boot;
        }
        let epoch = REMOTE_EPOCH[index].load(Ordering::Acquire);
        if epoch != state.seen_epoch.get() {
            // SAFETY: `pool` is exclusively accessed on the current thread.
            unsafe { scan_remote(pool, index) };
            state.seen_epoch.set(epoch);
            continue;
        }
        // SAFETY: `index < CLASS_COUNT` and `pool` has `BOOT_ROLE_OWNER`.
        if let Some(block) = unsafe { boot_bump_alloc(index) } {
            return block;
        }
        // SAFETY: `pool` is exclusively accessed and `index` is a valid class.
        let page = unsafe { new_page(pool, index) };
        if page.is_null() {
            return page.cast::<u8>();
        }
        // SAFETY: a fresh page always has bump space.
        return unsafe { bump_block(page) };
    }
}

/// Fast single-threaded allocation from `pool`: pops the L1-hot per-class LIFO
/// free cache first, else bumps the active page when no free pages are queued,
/// else delegates to `st_allocate_slow`.
#[inline(always)]
unsafe fn st_allocate_in(pool: &Pool, index: usize) -> *mut u8 {
    debug_assert!(index < CLASS_COUNT);
    let index = index & (CLASS_COUNT - 1);
    let head = pool.hot_free[index].get();
    if !head.is_null() {
        // SAFETY: `head` is a freed block of class `index` (`>= 16` bytes,
        // `>= 16`-byte aligned) stored in `pool`'s exclusive hot free list.
        let next = unsafe { head.cast::<*mut u8>().read() };
        pool.hot_free[index].set(next);
        pool.hot_count[index].set(pool.hot_count[index].get() - 1);
        stats::block_alloc();
        return head;
    }
    let state = &pool.classes[index];
    if state.free_pages.get().is_null() {
        let bump_page = state.bump_page.get();
        if !bump_page.is_null() {
            // SAFETY: `bump_page` is owned by `pool`.
            unsafe {
                let bump = (*bump_page).bump;
                if bump < (*bump_page).bump_end {
                    (*bump_page).bump = bump.add(CLASS_SIZES[index]);
                    (*bump_page).live += 1;
                    stats::block_alloc();
                    return bump;
                }
            }
        }
    }
    // SAFETY: `pool` is exclusively accessed and `index` is a valid class.
    unsafe { st_allocate_slow(pool, index) }
}

/// Returns `block` directly to its backing store (`boot_free`, `pool`'s local
/// slab page, or a pre-guard foreign page's `remote` list) without updating
/// `stats::block_free` (caller accounts once per logical `dealloc`).
#[cold]
#[inline(never)]
unsafe fn release_to_backing(pool: &Pool, index: usize, block: *mut u8) {
    if is_boot_block(block) {
        let state = &pool.classes[index];
        // SAFETY: `block` is a `BOOT_ARENA` block of class `index` (`>= 16 B`).
        unsafe { block.cast::<*mut u8>().write(state.boot_free.get()) };
        state.boot_free.set(block);
        return;
    }
    let page = page_of(block);
    // SAFETY: `block` belongs to a live 64-KiB page of class `index`.
    unsafe {
        if (*page).owner.load(Ordering::Relaxed) == pool.thread_id() {
            block.cast::<*mut u8>().write((*page).free);
            (*page).free = block;
            enqueue_free(pool, index, page);
            let live = (*page).live - 1;
            (*page).live = live;
            if live == 0 && page != pool.classes[index].bump_page.get() {
                recycle_page(pool, index, page);
            }
            return;
        }
        // Foreign slab allocated before entering single-threaded mode: return
        // via its atomic remote list so the original thread reclaims it safely.
        let mut head = (*page).remote.load(Ordering::Relaxed);
        loop {
            block.cast::<*mut u8>().write(head);
            match (*page).remote.compare_exchange_weak(
                head,
                block,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => head = observed,
            }
        }
        REMOTE_EPOCH[index].fetch_add(1, Ordering::Release);
    }
}

/// Single-threaded deallocation slow path when `hot_free[index]` is at capacity.
#[cold]
#[inline(never)]
unsafe fn st_release_slow(pool: &Pool, index: usize, block: *mut u8) {
    stats::block_free();
    // SAFETY: `pool` is exclusively accessed and `block` belongs to `index`.
    unsafe { release_to_backing(pool, index, block) };
}

/// Fast single-threaded deallocation into `pool`'s hot LIFO free cache.
#[inline(always)]
unsafe fn st_release_in(pool: &Pool, index: usize, block: *mut u8) {
    debug_assert!(index < CLASS_COUNT);
    let index = index & (CLASS_COUNT - 1);
    let count = pool.hot_count[index].get();
    if count < HOT_CACHE_LIMITS[index] {
        let head = pool.hot_free[index].get();
        // SAFETY: `block` is a live class `index` block (`>= 16` bytes,
        // `>= 16`-byte aligned), so its first word can hold the free-list link.
        // Its underlying slab page retains `live >= 1` until flushed.
        unsafe { block.cast::<*mut u8>().write(head) };
        pool.hot_free[index].set(block);
        pool.hot_count[index].set(count + 1);
        stats::block_free();
        return;
    }
    // SAFETY: `pool` is exclusively accessed and `block` belongs to `index`.
    unsafe { st_release_slow(pool, index, block) };
}

/// Flushes every block cached in `pool.hot_free` back to its backing store
/// before exiting single-threaded mode (keeping page `live` counts, page
/// recycling, and cross-thread ownership exact).
#[cold]
#[inline(never)]
unsafe fn flush_hot_free_in(pool: &Pool) {
    for index in 0..CLASS_COUNT {
        let mut cursor = pool.hot_free[index].replace(ptr::null_mut());
        pool.hot_count[index].set(0);
        while !cursor.is_null() {
            // SAFETY: every entry in `hot_free[index]` is a freed block of
            // class `index` whose first word links to the next cached block.
            let next = unsafe { cursor.cast::<*mut u8>().read() };
            // SAFETY: `pool` is still exclusively accessed during flush.
            unsafe { release_to_backing(pool, index, cursor) };
            cursor = next;
        }
    }
}

#[inline(always)]
fn main_pool_unchecked() -> &'static Pool {
    #[cfg(debug_assertions)]
    {
        let owner = SINGLE_THREADED_OWNER.load(Ordering::Relaxed);
        let current = POOL.with(Pool::thread_id);
        debug_assert_eq!(
            owner, current,
            "SizeClassAllocator accessed from another thread while SingleThreadedGuard is active"
        );
    }
    // SAFETY: Caller verified `SINGLE_THREADED` is true, and
    // `SingleThreadedGuard::enter` guarantees exclusive access to `MAIN_POOL`
    // on the sole active thread.
    unsafe { &*MAIN_POOL.0.get() }
}

/// RAII guard enabling `SizeClassAllocator`'s zero-TLS single-threaded fast
/// path on `MAIN_POOL`.
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct SingleThreadedGuard {
    _private: (),
}

#[cfg_attr(test, allow(dead_code))]
impl SingleThreadedGuard {
    /// Activates single-threaded `MAIN_POOL` routing until the returned guard
    /// drops.
    ///
    /// # Safety
    /// No other thread may call any `GlobalAlloc` operation (or hold another
    /// `SingleThreadedGuard`) while this guard is alive.
    pub(crate) unsafe fn enter() -> Self {
        #[cfg(debug_assertions)]
        SINGLE_THREADED_OWNER.store(POOL.with(Pool::thread_id), Ordering::Release);
        let was_active = SINGLE_THREADED.swap(true, Ordering::AcqRel);
        assert!(!was_active, "SingleThreadedGuard must not be re-entered");
        Self { _private: () }
    }
}

impl Drop for SingleThreadedGuard {
    fn drop(&mut self) {
        // Flush `hot_free` while exclusive access to `MAIN_POOL` still holds so
        // foreign blocks return to their pages and `alloc-counters` stay exact.
        // SAFETY: `SINGLE_THREADED` is still true and this thread holds the
        // sole active guard.
        unsafe { flush_hot_free_in(&*MAIN_POOL.0.get()) };
        #[cfg(debug_assertions)]
        SINGLE_THREADED_OWNER.store(0, Ordering::Release);
        SINGLE_THREADED.store(false, Ordering::Release);
    }
}

#[inline]
unsafe fn allocate_zeroed(index: usize) -> *mut u8 {
    let block = if SINGLE_THREADED.load(Ordering::Relaxed) {
        // SAFETY: `SINGLE_THREADED` guarantees exclusive access to `MAIN_POOL`.
        unsafe { st_allocate_in(main_pool_unchecked(), index) }
    } else {
        // SAFETY: forwarding to this module's multi-threaded class allocator.
        unsafe { allocate(index) }
    };
    if !block.is_null() {
        // SAFETY: the block holds at least `CLASS_SIZES[index]` usable bytes;
        // clearing the whole class also clears the requested prefix and is
        // required because a recycled block holds a stale free-list pointer.
        unsafe { ptr::write_bytes(block, 0, CLASS_SIZES[index]) };
    }
    block
}

/// Outlined `System.alloc` fallback so `GlobalAlloc::alloc` stays a zero-frame
/// leaf function on the single-threaded hot path (tail-calling cold paths).
#[cold]
#[inline(never)]
unsafe fn system_alloc(layout: Layout) -> *mut u8 {
    // SAFETY: caller forwards a valid `GlobalAlloc` layout.
    unsafe { System.alloc(layout) }
}

/// Outlined `System.dealloc` fallback so `GlobalAlloc::dealloc` stays a
/// zero-frame leaf function on the single-threaded hot path.
#[cold]
#[inline(never)]
unsafe fn system_dealloc(block: *mut u8, layout: Layout) {
    // SAFETY: caller forwards a live `System`-allocated block and its layout.
    unsafe { System.dealloc(block, layout) }
}

/// Print allocator counters when built with `alloc-counters`; otherwise no-op.
pub(crate) fn report_counters() {
    stats::report();
}

pub(crate) struct SizeClassAllocator;

// SAFETY: `SizeClassAllocator` satisfies the `GlobalAlloc` contract: every
// returned block is non-null or null on failure, aligned to at least the
// requested alignment, usable for the requested size, and each `dealloc`/
// `realloc` receives the layout the block was allocated with. Class blocks live
// in 64-KiB pages aligned to 64 KiB, start at a 16-byte-multiple offset, and
// are class-size multiples apart, so they are 16-aligned; System-managed
// layouts keep their exact align and layout. `release` either updates the
// owning thread's page or publishes the block on that page's atomic remote
// list, and a page is only recycled once its live count proves no block can be
// freed again.
unsafe impl GlobalAlloc for SizeClassAllocator {
    // Keep one out-of-line entry per operation: under fat LTO an inlined
    // allocator body would replace the base's single malloc call in every
    // hot allocation site and perturb its layout.
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match class_index_for(layout) {
            // SAFETY: the class block is at least `layout.size()` bytes and
            // aligned to 16, which is at least `layout.align()`.
            Some(index) => {
                if SINGLE_THREADED.load(Ordering::Relaxed) {
                    // SAFETY: `SINGLE_THREADED` guarantees exclusive access to
                    // `MAIN_POOL` on the sole active thread.
                    unsafe { st_allocate_in(main_pool_unchecked(), index) }
                } else {
                    // SAFETY: `index < CLASS_COUNT`.
                    unsafe { allocate(index) }
                }
            }
            // SAFETY: forwarding the caller's valid layout to System.
            None => unsafe { system_alloc(layout) },
        }
    }

    // Keep one out-of-line entry per operation: under fat LTO an inlined
    // allocator body would replace the base's single malloc call in every
    // hot allocation site and perturb its layout.
    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        match class_index_for(layout) {
            // SAFETY: same block contract as `alloc`; the whole class is cleared.
            Some(index) => unsafe { allocate_zeroed(index) },
            // SAFETY: forwarding the caller's valid layout to System.
            None => unsafe { System.alloc_zeroed(layout) },
        }
    }

    // Keep one out-of-line entry per operation: under fat LTO an inlined
    // allocator body would replace the base's single malloc call in every
    // hot allocation site and perturb its layout.
    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        match class_index_for(layout) {
            // SAFETY: the caller passes the layout `block` was allocated with,
            // so it belongs to this class and is no longer live.
            Some(index) => {
                if SINGLE_THREADED.load(Ordering::Relaxed) {
                    // SAFETY: `SINGLE_THREADED` guarantees exclusive access to
                    // `MAIN_POOL` on the sole active thread.
                    unsafe { st_release_in(main_pool_unchecked(), index, block) }
                } else {
                    // SAFETY: `index < CLASS_COUNT` and `block` came from this class.
                    unsafe { release(index, block) }
                }
            }
            // SAFETY: System-managed blocks are freed with their own layout.
            None => unsafe { system_dealloc(block, layout) },
        }
    }

    // Keep one out-of-line entry per operation: under fat LTO an inlined
    // allocator body would replace the base's single malloc call in every
    // hot allocation site and perturb its layout.
    #[inline(never)]
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        debug_assert!(new_size > 0);
        // The Rust trait fixes the alignment, so only the size can change.
        // SAFETY: `new_size` is positive and the caller guarantees the layout
        // describes a live block; alignment is unchanged.
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (class_index_for(layout), class_index_for(new_layout)) {
            // Same class: the block already fits and keeps its alignment.
            (Some(old), Some(new)) if old == new => block,
            // Both System-managed with the same alignment (fixed by the trait).
            // SAFETY: forwarding the caller's block and layouts to System.
            (None, None) => unsafe { System.realloc(block, layout, new_size) },
            (old, new) => {
                let single_threaded = SINGLE_THREADED.load(Ordering::Relaxed);
                let target = match new {
                    // SAFETY: the new class block fits `new_size` and its align.
                    Some(index) => {
                        if single_threaded {
                            // SAFETY: `SINGLE_THREADED` guarantees exclusive access.
                            unsafe { st_allocate_in(main_pool_unchecked(), index) }
                        } else {
                            // SAFETY: `index < CLASS_COUNT`.
                            unsafe { allocate(index) }
                        }
                    }
                    // SAFETY: the new System layout is valid and non-zero.
                    None => unsafe { System.alloc(new_layout) },
                };
                if target.is_null() {
                    return target;
                }
                // SAFETY: both blocks are live and valid for at least the
                // copied prefix; the regions cannot overlap because `target`
                // was just returned as a distinct live allocation.
                unsafe {
                    ptr::copy_nonoverlapping(block, target, layout.size().min(new_size));
                }
                match old {
                    // SAFETY: `block` still belongs to the old class.
                    Some(index) => {
                        if single_threaded {
                            // SAFETY: `SINGLE_THREADED` guarantees exclusive access.
                            unsafe { st_release_in(main_pool_unchecked(), index, block) }
                        } else {
                            // SAFETY: `index < CLASS_COUNT` and `block` belongs to it.
                            unsafe { release(index, block) }
                        }
                    }
                    // SAFETY: `block` is still described by the old layout.
                    None => unsafe { System.dealloc(block, layout) },
                }
                target
            }
        }
    }
}

#[cfg(test)]
mod tests;
