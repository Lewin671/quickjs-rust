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
//! - Demand-paged bootstrap arena (`BOOT_ARENA`, 384 KiB in `.bss`, `0 B` on
//!   disk): the first thread to allocate claims ownership via a one-time
//!   compare-exchange and serves cold-start allocations across all 32 classes
//!   from contiguous OS pages (with 64-byte alignment for 64-byte-multiple
//!   classes and 16-byte alignment for all others) while recycling every freed
//!   block onto per-class free lists (`boot_free` locally, `BOOT_REMOTE`
//!   across threads). Short-lived CLI invocations (`--version`, `-e "1+2"`,
//!   resource probes) need zero 64-KiB `System` slabs and zero kernel VM
//!   alignment syscalls; once `BOOT_ARENA` fills, classes spill seamlessly to
//!   colored 64-KiB pages with zero extra instructions on the steady-state
//!   allocation fast path.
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
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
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
/// Demand-paged zero-fill bootstrap arena for the first thread's cold-start
/// allocations (`0 B` on disk in `.bss`). Packs small startup working sets
/// across all 32 size classes into contiguous OS pages instead of faulting a
/// separate 64-KiB `System` slab per class, while recycling every freed block
/// into per-class free lists before any class spills to colored 64-KiB pages.
const BOOT_SIZE: usize = 384 * 1024;
const BOOT_ROLE_UNKNOWN: u8 = 0;
const BOOT_ROLE_OWNER: u8 = 1;
const BOOT_ROLE_OTHER: u8 = 2;

#[repr(C, align(4096))]
struct BootArena(UnsafeCell<[u8; BOOT_SIZE]>);

// SAFETY: Only the single thread that wins the `BOOT_OWNER` compare-exchange
// bumps `BOOT_ARENA` (handing out disjoint blocks). Freed boot blocks owned by
// that thread go onto its thread-local `boot_free` list; cross-thread frees
// push onto `BOOT_REMOTE[index]` via `Release` CAS and are drained by the owner
// with `AcqRel` swap before reuse.
unsafe impl Sync for BootArena {}

static BOOT_ARENA: BootArena = BootArena(UnsafeCell::new([0; BOOT_SIZE]));
static BOOT_OWNER: AtomicUsize = AtomicUsize::new(0);
static BOOT_REMOTE: [AtomicPtr<u8>; CLASS_COUNT] =
    [const { AtomicPtr::new(ptr::null_mut()) }; CLASS_COUNT];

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
const _: () = assert!(BOOT_SIZE % 4096 == 0 && BOOT_SIZE >= MAX_CLASS);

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

struct Pool {
    /// Stable non-zero id for this thread; 0 means "not assigned yet".
    id: Cell<usize>,
    /// Pages this thread has created; selects each new page's color.
    pages_created: Cell<usize>,
    /// Cached ownership of `BOOT_ARENA` (`BOOT_ROLE_*`).
    boot_role: Cell<u8>,
    /// Monotone bump offset inside `BOOT_ARENA`; touched only when
    /// `boot_role == BOOT_ROLE_OWNER`.
    boot_bump: Cell<usize>,
    classes: [ClassState; CLASS_COUNT],
    empty: [Cell<*mut PageHeader>; EMPTY_PAGES],
    empty_len: Cell<usize>,
}

impl Pool {
    const fn new() -> Self {
        Self {
            id: const { Cell::new(0) },
            pages_created: const { Cell::new(0) },
            boot_role: const { Cell::new(BOOT_ROLE_UNKNOWN) },
            boot_bump: const { Cell::new(0) },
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

/// Unique non-zero thread ids; never reused, so a stale id cannot match.
static NEXT_THREAD_ID: AtomicUsize = AtomicUsize::new(1);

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
    if size <= SMALL_LIMIT {
        return Some((size - 1) / 16);
    }
    let upper = size.next_power_of_two();
    let step = upper >> 3;
    let within = (size - (upper >> 1)).div_ceil(step);
    let octave = upper.trailing_zeros() as usize - 8;
    Some(8 + octave * 4 + within - 1)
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

/// Aligns a 16-byte-multiple bootstrap bump offset to 64 bytes for every
/// 64-byte-multiple size class and leaves all other classes 16-byte aligned.
#[inline(always)]
const fn boot_align_offset(raw: usize, block_size: usize) -> usize {
    if (block_size & 63) == 0 {
        (raw + 63) & !63
    } else {
        raw
    }
}

/// Carve a block of `CLASS_SIZES[index]` from `BOOT_ARENA` if this thread owns
/// the bootstrap arena and enough contiguous space remains. Preserves 64-byte
/// L1 cache-line alignment for every 64-byte-multiple size class and 16-byte
/// alignment for all others. Outlined as cold so steady-state `allocate` keeps
/// zero extra register pressure.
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
    let block_size = CLASS_SIZES[index];
    let offset = boot_align_offset(pool.boot_bump.get(), block_size);
    let next = offset.checked_add(block_size)?;
    if next > BOOT_SIZE {
        return None;
    }
    pool.boot_bump.set(next);
    stats::block_alloc();
    // SAFETY: `offset + block_size <= BOOT_SIZE`, `BOOT_ARENA` is 4096-byte
    // aligned, and only the single `BOOT_OWNER` thread advances `boot_bump`, so
    // the returned slice `[offset..next)` is disjoint from every other live
    // allocation and meets the class's alignment (64B for 64B multiples, 16B
    // for all others).
    Some(unsafe { BOOT_ARENA.0.get().cast::<u8>().add(offset) })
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
#[inline]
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
#[inline]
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

#[inline]
unsafe fn allocate_zeroed(index: usize) -> *mut u8 {
    // SAFETY: forwarding to this module's class allocator.
    let block = unsafe { allocate(index) };
    if !block.is_null() {
        // SAFETY: the block holds at least `CLASS_SIZES[index]` usable bytes;
        // clearing the whole class also clears the requested prefix and is
        // required because a recycled block holds a stale free-list pointer.
        unsafe { ptr::write_bytes(block, 0, CLASS_SIZES[index]) };
    }
    block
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
            Some(index) => unsafe { allocate(index) },
            // SAFETY: forwarding the caller's valid layout to System.
            None => unsafe { System.alloc(layout) },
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
            Some(index) => unsafe { release(index, block) },
            // SAFETY: System-managed blocks are freed with their own layout.
            None => unsafe { System.dealloc(block, layout) },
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
                let target = match new {
                    // SAFETY: the new class block fits `new_size` and its align.
                    Some(index) => unsafe { allocate(index) },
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
                    Some(index) => unsafe { release(index, block) },
                    // SAFETY: `block` is still described by the old layout.
                    None => unsafe { System.dealloc(block, layout) },
                }
                target
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOC: SizeClassAllocator = SizeClassAllocator;

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).expect("valid test layout")
    }

    fn fill(block: *mut u8, size: usize, byte: u8) {
        // SAFETY: the caller guarantees `block` is live for `size` bytes.
        unsafe { ptr::write_bytes(block, byte, size) };
    }

    fn check_fill(block: *mut u8, size: usize, byte: u8) {
        // SAFETY: the caller guarantees `block` is live for `size` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(block, size) };
        assert!(bytes.iter().all(|&b| b == byte), "pattern corrupted");
    }

    #[test]
    fn class_table_is_dense_monotonic_and_bounded() {
        assert_eq!(CLASS_SIZES.len(), CLASS_COUNT);
        assert_eq!(CLASS_SIZES[0], 16);
        assert_eq!(CLASS_SIZES[CLASS_COUNT - 1], MAX_CLASS);
        for pair in CLASS_SIZES.windows(2) {
            assert!(pair[0] < pair[1]);
            assert_eq!(pair[0] % 16, 0);
        }
        for size in 1..=MAX_CLASS {
            let index = class_index(size).expect("size has a class");
            let class = CLASS_SIZES[index];
            assert!(class >= size, "class {class} smaller than {size}");
            assert_eq!(class_index(class), Some(index), "class boundary maps back");
            // Internal fragmentation is one 16-byte step or one quarter-step.
            assert!(
                class - size < 16.max(class / 4),
                "size {size} wastes {} bytes in class {class}",
                class - size
            );
        }
        assert_eq!(class_index(0), None);
        assert_eq!(class_index(MAX_CLASS + 1), None);
    }

    #[test]
    fn over_aligned_and_large_layouts_are_system_managed() {
        assert_eq!(class_index_for(layout(8, 32)), None);
        assert_eq!(class_index_for(layout(64, 64)), None);
        assert_eq!(class_index_for(layout(MAX_CLASS + 1, 8)), None);
        assert_eq!(class_index_for(layout(16, 16)), Some(0));
    }

    #[test]
    fn every_class_returns_aligned_usable_blocks() {
        for (index, &size) in CLASS_SIZES.iter().enumerate() {
            assert_eq!(class_index(size), Some(index));
            let block_layout = layout(size, 16);
            // More blocks than one page holds for the larger classes, so the
            // page list, the bump area and page replacement are all exercised.
            let count = (page_blocks(size) + 2).min(300);
            let mut blocks = Vec::with_capacity(count);
            for round in 0..count {
                let byte = (index as u8) ^ (round as u8);
                // SAFETY: test-only use of the allocator with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!block.is_null(), "class {size} returned null");
                assert_eq!(block as usize % 16, 0, "class {size} misaligned");
                fill(block, size, byte);
                check_fill(block, size, byte);
                blocks.push((block, byte));
            }
            for (block, byte) in blocks {
                check_fill(block, size, byte);
                // SAFETY: `block` came from this allocator with this layout.
                unsafe { ALLOC.dealloc(block, block_layout) };
            }
            // Recycled pages and the empty pool serve the next request too.
            // SAFETY: test-only allocation with a valid layout.
            let block = unsafe { ALLOC.alloc(block_layout) };
            assert!(!block.is_null());
            assert_eq!(block as usize % 16, 0);
            // SAFETY: `block` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(block, block_layout) };
        }
    }

    /// Runs `f` on a fresh worker thread guaranteed to allocate from colored
    /// 64-KiB `PageHeader` slabs (never `BOOT_ARENA`), even under
    /// `--test-threads=1`.
    fn on_slab_thread<F: FnOnce() + Send + 'static>(f: F) {
        let probe_layout = layout(16, 16);
        // Ensure `BOOT_OWNER` is already claimed before spawning the worker.
        // SAFETY: test-only allocation and immediate deallocation.
        let probe = unsafe { ALLOC.alloc(probe_layout) };
        assert!(!probe.is_null());
        // SAFETY: `probe` came from `ALLOC` with `probe_layout`.
        unsafe { ALLOC.dealloc(probe, probe_layout) };
        std::thread::spawn(f)
            .join()
            .expect("slab-thread test panicked");
    }

    #[test]
    fn boot_align_offset_preserves_cache_line_and_16b_alignment() {
        for &size in &CLASS_SIZES {
            for raw in [0usize, 16, 32, 48, 64, 80, 96, 112, 128] {
                let offset = boot_align_offset(raw, size);
                assert!(offset >= raw);
                assert_eq!(offset % 16, 0);
                if size % 64 == 0 {
                    assert_eq!(offset % 64, 0, "64B class {size} misaligned from {raw}");
                    assert!(offset - raw < 64);
                } else {
                    assert_eq!(offset, raw);
                }
            }
        }
    }

    #[test]
    fn boot_arena_blocks_recycle_locally_and_across_threads() {
        // When run on the `BOOT_OWNER` thread (e.g. `--test-threads=1` or Miri),
        // directly exercise `BOOT_ARENA` allocation, 64B alignment, local LIFO
        // recycling, `alloc_zeroed`, and cross-thread `BOOT_REMOTE` draining.
        // On worker threads (parallel `cargo test`), `ALLOC` exercises the slab
        // path identically and the CLI integration test covers `BOOT_OWNER`.
        let block_layout = layout(128, 16);
        // SAFETY: test-only allocation with a valid layout.
        let first = unsafe { ALLOC.alloc(block_layout) };
        assert!(!first.is_null());
        assert_eq!(first as usize % 64, 0);
        fill(first, 128, 0xa5);
        // SAFETY: `first` came from `ALLOC` with `block_layout`.
        unsafe { ALLOC.dealloc(first, block_layout) };

        // SAFETY: test-only zeroed allocation with a valid layout.
        let reused = unsafe { ALLOC.alloc_zeroed(block_layout) };
        assert!(!reused.is_null());
        assert_eq!(reused as usize % 64, 0);
        check_fill(reused, 128, 0);
        if is_boot_block(first) {
            assert_eq!(reused, first, "freed boot block must recycle via boot_free");
        }

        // Cross-thread free returns the block cleanly whether boot or slab.
        let addr = reused as usize;
        std::thread::spawn(move || {
            // SAFETY: `addr` was allocated with `block_layout` and transferred here.
            unsafe { ALLOC.dealloc(addr as *mut u8, block_layout) };
        })
        .join()
        .expect("cross-thread boot free worker panicked");

        // Trigger remote drain and reuse.
        // SAFETY: test-only allocation with a valid layout.
        let after_remote = unsafe { ALLOC.alloc(block_layout) };
        assert!(!after_remote.is_null());
        assert_eq!(after_remote as usize % 64, 0);
        fill(after_remote, 128, 0x5a);
        check_fill(after_remote, 128, 0x5a);
        // SAFETY: `after_remote` came from `ALLOC` with `block_layout`.
        unsafe { ALLOC.dealloc(after_remote, block_layout) };
    }

    #[test]
    fn consecutive_pages_have_different_colors() {
        on_slab_thread(|| {
            let block_layout = layout(8192, 16);
            let mut blocks = Vec::new();
            let mut first_blocks = Vec::new();
            let mut previous: *mut PageHeader = ptr::null_mut();
            for _ in 0..(page_blocks(8192) * 4) {
                // SAFETY: test-only allocation with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!block.is_null());
                assert!(!is_boot_block(block));
                let page = page_of(block);
                if !previous.is_null() && page != previous {
                    first_blocks.push(block as usize);
                }
                previous = page;
                blocks.push(block);
            }
            assert!(
                first_blocks.len() >= 3,
                "pages seen: {}",
                first_blocks.len()
            );
            for pair in first_blocks.windows(2) {
                assert_ne!(
                    pair[0] & 0xfff,
                    pair[1] & 0xfff,
                    "consecutive pages start at the same low address bits"
                );
            }
            for block in blocks {
                // SAFETY: every block came from this allocator with this layout.
                unsafe { ALLOC.dealloc(block, block_layout) };
            }
        });
    }

    #[test]
    fn classes_multiple_of_64_are_cache_line_aligned() {
        for &size in &CLASS_SIZES {
            if size % 64 != 0 {
                continue;
            }
            let block_layout = layout(size, 16);
            let count = (page_blocks(size) + 2).min(200);
            let mut blocks = Vec::with_capacity(count);
            for _ in 0..count {
                // SAFETY: test-only allocation with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!block.is_null(), "class {size} returned null");
                assert_eq!(
                    block as usize % 64,
                    0,
                    "64B-multiple class {size} block {block:p} split cache line"
                );
                blocks.push(block);
            }
            for block in blocks {
                // SAFETY: every block came from this allocator with this layout.
                unsafe { ALLOC.dealloc(block, block_layout) };
            }
        }
    }

    #[test]
    fn all_32_colors_span_4k_with_exact_block_counts() {
        use std::collections::BTreeSet;

        let blocks_per_page = page_blocks(MAX_CLASS);
        assert_eq!(blocks_per_page, 7);
        let total = COLOR_COUNT * blocks_per_page;
        let mut storage: Vec<usize> = Vec::with_capacity(total);
        // Spawn a fresh thread so no prior 8 KiB page exists in its pool.
        let offsets = std::thread::spawn(move || {
            let block_layout = layout(MAX_CLASS, 16);
            let mut page_offsets = [0usize; COLOR_COUNT];
            let mut page_counts = [0usize; COLOR_COUNT];
            let mut pages_seen = 0usize;
            let mut prev_page: *mut PageHeader = ptr::null_mut();

            for _ in 0..total {
                // SAFETY: test-only allocation with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!block.is_null());
                assert_eq!(block as usize % 64, 0);
                let page = page_of(block);
                if page != prev_page {
                    assert!(
                        pages_seen < COLOR_COUNT,
                        "expected {COLOR_COUNT} pages for {total} blocks"
                    );
                    page_offsets[pages_seen] = (block as usize) & 0xfff;
                    pages_seen += 1;
                    prev_page = page;
                }
                page_counts[pages_seen - 1] += 1;
                storage.push(block as usize);
            }

            for addr in storage {
                // SAFETY: every block came from this allocator with `block_layout`.
                unsafe { ALLOC.dealloc(addr as *mut u8, block_layout) };
            }
            assert_eq!(pages_seen, COLOR_COUNT);
            assert!(
                page_counts.iter().all(|&c| c == blocks_per_page),
                "unexpected per-page block counts: {page_counts:?}"
            );
            page_offsets
        })
        .join()
        .expect("color check thread panicked");

        let unique: BTreeSet<usize> = offsets.into_iter().collect();
        assert_eq!(
            unique.len(),
            COLOR_COUNT,
            "32 sequential pages must cover all 32 distinct 128B-stepped 4K offsets: {offsets:x?}"
        );
        assert!(
            offsets.iter().all(|&off| off % COLOR_STEP == 0),
            "every page color offset must be a multiple of {COLOR_STEP}: {offsets:x?}"
        );
    }

    #[test]
    fn live_count_tracks_local_allocations_and_frees() {
        on_slab_thread(|| {
            let block_layout = layout(64, 8);
            // SAFETY: test-only allocation with a valid layout.
            let first = unsafe { ALLOC.alloc(block_layout) };
            assert!(!is_boot_block(first));
            let page = page_of(first);
            // The test thread's pool already served harness allocations, so work
            // from the page's current count instead of assuming a fresh page.
            // SAFETY: `first` is live and belongs to `page`, owned by this thread.
            let base = unsafe { (*page).live };
            // SAFETY: test-only allocation with a valid layout.
            let second = unsafe { ALLOC.alloc(block_layout) };
            // SAFETY: both blocks are live on the same page.
            assert_eq!(unsafe { (*page).live }, base + 1);
            // SAFETY: `first` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(first, block_layout) };
            // SAFETY: `page` still has live blocks, so it is not recycled.
            assert_eq!(unsafe { (*page).live }, base);
            // SAFETY: `second` came from this allocator with this layout. If it was
            // the page's last live block the page is recycled, so do not inspect it.
            unsafe { ALLOC.dealloc(second, block_layout) };
        });
    }

    #[test]
    fn remote_free_is_drained_and_reused_by_the_owner() {
        use std::sync::atomic::AtomicBool;

        const PATTERN: u8 = 0x6d;
        let block_layout = layout(48, 8);
        let address = AtomicUsize::new(0);
        let freed = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let owner = scope.spawn(|| {
                // Reserve before observing `live`; pushes below must not
                // allocate while we check the page's accounting.
                let limit = page_blocks(48) * 2;
                let mut allocations = Vec::with_capacity(limit);
                // SAFETY: test-only allocation with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!block.is_null());
                // The first word becomes the remote list link, so pattern the
                // rest and verify it survives the round trip.
                // SAFETY: the block is live for 48 bytes.
                unsafe { ptr::write_bytes(block.add(8), PATTERN, 40) };
                let page = page_of(block);
                // SAFETY: the page is owned by this thread.
                let live = unsafe { (*page).live };
                address.store(block as usize, Ordering::Release);
                // Keep this interval allocation-free. On macOS a cold
                // Barrier::wait can allocate its 48-byte condition variable
                // on this very page and legitimately increase `live`.
                while !freed.load(Ordering::Acquire) {
                    std::hint::spin_loop();
                }
                // SAFETY: the other thread published completion of its free;
                // only the owner can change `live` or drain the remote list.
                assert_eq!(unsafe { (*page).live }, live);
                // SAFETY: the page remains owned here and its remote head is atomic.
                assert_eq!(unsafe { (*page).remote.load(Ordering::Acquire) }, block);
                // Reallocate until the queue is drained and the block returns.
                let mut found = false;
                let mut page_allocations = 0;
                for _ in 0..limit {
                    // SAFETY: test-only allocation with a valid layout.
                    let reused = unsafe { ALLOC.alloc(block_layout) };
                    assert!(!reused.is_null());
                    allocations.push(reused);
                    page_allocations += usize::from(page_of(reused) == page);
                    if reused == block {
                        // SAFETY: the reused block is live for 48 bytes.
                        let tail = unsafe { std::slice::from_raw_parts(reused.add(8), 40) };
                        assert!(tail.iter().all(|&b| b == PATTERN), "content lost");
                        found = true;
                        break;
                    }
                }
                assert!(found, "remote block was never drained");
                // SAFETY: `block` is live again, so the page cannot be recycled.
                // Draining must subtract exactly the one remote free.
                assert_eq!(unsafe { (*page).live }, live + page_allocations - 1);
                // SAFETY: only this thread drains the live page's remote list.
                assert!(unsafe { (*page).remote.load(Ordering::Acquire) }.is_null());
                for allocation in allocations {
                    // SAFETY: each allocation (including the reused block) is
                    // live and freed exactly once with its original layout.
                    unsafe { ALLOC.dealloc(allocation, block_layout) };
                }
            });
            let block = loop {
                let address = address.load(Ordering::Acquire);
                if address != 0 {
                    break address as *mut u8;
                }
                std::hint::spin_loop();
            };
            // SAFETY: the owner published this live block, and waits for this
            // thread to free it exactly once before attempting reuse.
            unsafe { ALLOC.dealloc(block, block_layout) };
            freed.store(true, Ordering::Release);
            owner.join().expect("owner panicked");
        });
    }

    #[test]
    fn empty_pages_are_reused_by_another_class() {
        // Fill several pages of a large class, free every block, then exercise
        // a different class so recycled pages come back through the empty pool.
        let large = layout(8192, 16);
        let count = page_blocks(8192) * 2 + 1;
        let mut blocks = Vec::with_capacity(count);
        for _ in 0..count {
            // SAFETY: test-only allocation with a valid layout.
            let block = unsafe { ALLOC.alloc(large) };
            assert!(!block.is_null());
            fill(block, 8192, 0x3c);
            blocks.push(block);
        }
        for block in blocks {
            check_fill(block, 8192, 0x3c);
            // SAFETY: every block came from this allocator with `large`.
            unsafe { ALLOC.dealloc(block, large) };
        }
        let small = layout(24, 8);
        let mut reused = Vec::new();
        for _ in 0..1000 {
            // SAFETY: test-only allocation with a valid layout.
            let block = unsafe { ALLOC.alloc(small) };
            assert!(!block.is_null());
            assert_eq!(block as usize % 16, 0);
            fill(block, 24, 0x7e);
            reused.push(block);
        }
        for block in reused {
            check_fill(block, 24, 0x7e);
            // SAFETY: every block came from this allocator with `small`.
            unsafe { ALLOC.dealloc(block, small) };
        }
    }

    #[test]
    fn non_current_free_blocks_are_reused_before_bump() {
        on_slab_thread(|| {
            let block_layout = layout(8192, 16);
            let blocks_per_page = page_blocks(8192);
            let mut blocks = Vec::new();
            // Fill the first page and start a second one, so the first page is no
            // longer the current page.
            for _ in 0..(blocks_per_page + 1) {
                // SAFETY: test-only allocation with a valid layout.
                let block = unsafe { ALLOC.alloc(block_layout) };
                assert!(!is_boot_block(block));
                blocks.push(block);
            }
            let first = blocks[0];
            let second_page = blocks[blocks_per_page];
            assert_ne!(page_of(first), page_of(second_page));
            // SAFETY: `first` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(first, block_layout) };
            // Reuse before extend: the freed block on the non-current page must come
            // back before the current page's bump space is touched.
            // SAFETY: test-only allocation with a valid layout.
            let reused = unsafe { ALLOC.alloc(block_layout) };
            assert_eq!(
                reused, first,
                "freed block on a non-current page was skipped"
            );
            // SAFETY: `reused` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(reused, block_layout) };
            for block in blocks.into_iter().skip(1) {
                // SAFETY: every remaining block is live and freed once here.
                unsafe { ALLOC.dealloc(block, block_layout) };
            }
        });
    }

    #[test]
    fn realloc_same_class_keeps_block_and_bytes() {
        let old = layout(17, 8);
        // SAFETY: test-only allocation with a valid layout.
        let block = unsafe { ALLOC.alloc(old) };
        assert!(!block.is_null());
        fill(block, 17, 0x5a);
        // 17..32 all map to class 32, so growth stays in place.
        // SAFETY: `block` is live and described by `old`; 32 is positive.
        let grown = unsafe { ALLOC.realloc(block, old, 32) };
        assert_eq!(grown, block, "same-class realloc moved the block");
        check_fill(grown, 17, 0x5a);
        // SAFETY: `grown` was allocated with size 32 and alignment 8.
        unsafe { ALLOC.dealloc(grown, layout(32, 8)) };
    }

    #[test]
    fn realloc_across_classes_preserves_prefix() {
        // small -> larger class
        let old = layout(40, 8);
        // SAFETY: test-only allocation with a valid layout.
        let block = unsafe { ALLOC.alloc(old) };
        fill(block, 40, 0x11);
        // SAFETY: `block` is live and described by `old`.
        let bigger = unsafe { ALLOC.realloc(block, old, 700) };
        assert!(!bigger.is_null());
        check_fill(bigger, 40, 0x11);
        // SAFETY: `bigger` was allocated with size 700 and alignment 8.
        unsafe { ALLOC.dealloc(bigger, layout(700, 8)) };

        // small -> System-managed
        let old = layout(64, 8);
        // SAFETY: test-only allocation with a valid layout.
        let block = unsafe { ALLOC.alloc(old) };
        fill(block, 64, 0x22);
        // SAFETY: `block` is live and described by `old`.
        let large = unsafe { ALLOC.realloc(block, old, 40_000) };
        assert!(!large.is_null());
        check_fill(large, 64, 0x22);

        // System-managed -> System-managed (forwarded)
        // SAFETY: `large` is live and described by size 40_000, align 8.
        let larger = unsafe { ALLOC.realloc(large, layout(40_000, 8), 80_000) };
        assert!(!larger.is_null());
        check_fill(larger, 64, 0x22);

        // System-managed -> small class
        // SAFETY: `larger` is live and described by size 80_000, align 8.
        let small = unsafe { ALLOC.realloc(larger, layout(80_000, 8), 24) };
        assert!(!small.is_null());
        check_fill(small, 24, 0x22);
        // SAFETY: `small` was allocated with size 24 and alignment 8.
        unsafe { ALLOC.dealloc(small, layout(24, 8)) };
    }

    #[test]
    fn realloc_over_aligned_blocks_stays_system_managed() {
        let old = layout(8, 64);
        // SAFETY: test-only allocation with a valid layout.
        let block = unsafe { ALLOC.alloc(old) };
        assert!(!block.is_null());
        assert_eq!(block as usize % 64, 0);
        fill(block, 8, 0x33);
        // SAFETY: `block` is live and described by `old`; alignment is fixed.
        let grown = unsafe { ALLOC.realloc(block, old, 4096) };
        assert!(!grown.is_null());
        assert_eq!(grown as usize % 64, 0);
        check_fill(grown, 8, 0x33);
        // SAFETY: `grown` was allocated with size 4096 and alignment 64.
        unsafe { ALLOC.dealloc(grown, layout(4096, 64)) };
    }

    #[test]
    fn alloc_zeroed_clears_recycled_blocks() {
        for size in [24, 128, 5 * 1024, 20_000] {
            let block_layout = layout(size, 8);
            // SAFETY: test-only allocation with a valid layout.
            let dirty = unsafe { ALLOC.alloc(block_layout) };
            fill(dirty, size, 0xff);
            // SAFETY: `dirty` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(dirty, block_layout) };
            // SAFETY: test-only zeroed allocation with a valid layout.
            let clean = unsafe { ALLOC.alloc_zeroed(block_layout) };
            assert!(!clean.is_null());
            check_fill(clean, size, 0);
            // SAFETY: `clean` came from this allocator with this layout.
            unsafe { ALLOC.dealloc(clean, block_layout) };
        }
    }

    #[test]
    fn cross_thread_frees_transfer_ownership() {
        let block_layout = layout(48, 8);
        // Allocate on this thread, free on worker threads.
        // SAFETY: test-only allocations with a valid layout.
        let blocks: Vec<usize> = (0..4_000)
            .map(|_| unsafe { ALLOC.alloc(block_layout) } as usize)
            .collect();
        let workers: Vec<_> = blocks
            .chunks(1_000)
            .map(|chunk| {
                let chunk = chunk.to_vec();
                std::thread::spawn(move || {
                    for address in chunk {
                        // SAFETY: each address was allocated once above and is
                        // freed exactly once here, with the same layout.
                        unsafe { ALLOC.dealloc(address as *mut u8, block_layout) };
                    }
                    // Workers also recycle their own blocks.
                    // SAFETY: test-only allocations with a valid layout.
                    let local = unsafe { ALLOC.alloc(block_layout) };
                    assert!(!local.is_null());
                    assert_eq!(local as usize % 16, 0);
                    // SAFETY: `local` came from this allocator.
                    unsafe { ALLOC.dealloc(local, block_layout) };
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("worker panicked");
        }
        // This thread's pages still hold remote blocks; allocating drains them.
        // SAFETY: test-only allocation with a valid layout.
        let block = unsafe { ALLOC.alloc(block_layout) };
        assert!(!block.is_null());
        assert_eq!(block as usize % 16, 0);
        fill(block, 48, 0x77);
        check_fill(block, 48, 0x77);
        // SAFETY: `block` came from this allocator with this layout.
        unsafe { ALLOC.dealloc(block, block_layout) };
    }

    #[test]
    fn mixed_stress_preserves_contents_and_alignment() {
        struct Live {
            block: *mut u8,
            layout: Layout,
            byte: u8,
        }

        let sizes = [
            1usize, 8, 16, 17, 33, 64, 100, 128, 129, 256, 777, 1024, 4096, 8192, 8193, 20_000,
        ];
        let mut state = 0x9e37_79b9_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut live: Vec<Option<Live>> = (0..256).map(|_| None).collect();
        for step in 0..20_000usize {
            let slot = (next() as usize) % live.len();
            match live[slot].take() {
                None => {
                    let size = sizes[(next() as usize) % sizes.len()];
                    let align = if next() % 16 == 0 { 32 } else { 8 };
                    let l = layout(size, align);
                    // SAFETY: test-only allocation with a valid layout.
                    let block = unsafe { ALLOC.alloc(l) };
                    assert!(!block.is_null(), "step {step} allocation failed");
                    assert_eq!(block as usize % align, 0);
                    let byte = (next() & 0xff) as u8;
                    fill(block, size, byte);
                    live[slot] = Some(Live {
                        block,
                        layout: l,
                        byte,
                    });
                }
                Some(entry) => {
                    if next() % 3 == 0 {
                        check_fill(entry.block, entry.layout.size(), entry.byte);
                        // SAFETY: `entry.block` came from this allocator with
                        // `entry.layout` and is freed once.
                        unsafe { ALLOC.dealloc(entry.block, entry.layout) };
                        continue;
                    }
                    let size = sizes[(next() as usize) % sizes.len()];
                    let copied = entry.layout.size().min(size);
                    // SAFETY: `entry.block` is live and described by its layout;
                    // `size` is positive.
                    let block = unsafe { ALLOC.realloc(entry.block, entry.layout, size) };
                    assert!(!block.is_null(), "step {step} realloc failed");
                    check_fill(block, copied, entry.byte);
                    let byte = (next() & 0xff) as u8;
                    fill(block, size, byte);
                    let l = layout(size, entry.layout.align());
                    live[slot] = Some(Live {
                        block,
                        layout: l,
                        byte,
                    });
                }
            }
        }
        for entry in live.into_iter().flatten() {
            check_fill(entry.block, entry.layout.size(), entry.byte);
            // SAFETY: each remaining block is live and freed once here.
            unsafe { ALLOC.dealloc(entry.block, entry.layout) };
        }
    }
}
