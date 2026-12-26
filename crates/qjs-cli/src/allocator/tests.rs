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
fn boot_mini_slabs_are_disjoint_colored_and_aligned() {
    use std::collections::BTreeSet;

    let arena_base = BOOT_ARENA.0.get() as usize;
    assert_eq!(arena_base % 4096, 0, "BOOT_ARENA must be 4 KiB aligned");

    let mut colors = BTreeSet::new();
    let mut cursor = 0usize;
    for index in 0..CLASS_COUNT {
        let slab_size = BOOT_CLASS_SIZES[index];
        let start = BOOT_CLASS_STARTS[index] as usize;
        let usable = BOOT_CLASS_USABLE[index] as usize;
        let block_size = CLASS_SIZES[index];

        assert_eq!(slab_size % 4096, 0);
        assert_eq!(start, cursor + index * COLOR_STEP);
        assert_eq!(start + usable, cursor + slab_size);
        assert!(usable >= block_size);

        let first_addr = arena_base + start;
        let color = first_addr & 0xfff;
        assert_eq!(color, index * COLOR_STEP);
        assert!(
            colors.insert(color),
            "duplicate boot mini-slab color {color}"
        );

        let blocks = usable / block_size;
        assert!(blocks >= 1);
        for b in 0..blocks.min(8) {
            let addr = first_addr + b * block_size;
            assert!(is_boot_block(addr as *mut u8));
            assert_eq!(addr % 16, 0);
            if block_size % 64 == 0 {
                assert_eq!(
                    addr % 64,
                    0,
                    "64B class {block_size} misaligned at block {b}"
                );
            }
        }
        cursor += slab_size;
    }
    assert_eq!(cursor, BOOT_SIZE);
    assert_eq!(colors.len(), COLOR_COUNT);
    assert!(!is_boot_block((arena_base + BOOT_SIZE) as *mut u8));
}

#[test]
fn boot_arena_blocks_recycle_locally_and_across_threads() {
    // When run on the `BOOT_OWNER` thread (e.g. `--test-threads=1` or Miri),
    // directly exercise per-class `BOOT_ARENA` allocation, 64B alignment,
    // 128B cross-class color separation, local LIFO recycling, `alloc_zeroed`,
    // and cross-thread `BOOT_REMOTE` draining. On worker threads (parallel
    // `cargo test`), `ALLOC` exercises the slab path identically and the CLI
    // integration test covers `BOOT_OWNER`.
    let block_layout = layout(128, 16);
    let other_layout = layout(64, 16);
    // SAFETY: test-only allocation with a valid layout.
    let first = unsafe { ALLOC.alloc(block_layout) };
    // SAFETY: test-only allocation with a valid layout.
    let other = unsafe { ALLOC.alloc(other_layout) };
    assert!(!first.is_null() && !other.is_null());
    assert_eq!(first as usize % 64, 0);
    assert_eq!(other as usize % 64, 0);
    if is_boot_block(first) && is_boot_block(other) {
        let idx128 = class_index(128).expect("128B class");
        let idx64 = class_index(64).expect("64B class");
        let base = BOOT_ARENA.0.get() as usize;
        let first_off = first as usize - base;
        let other_off = other as usize - base;
        assert!(
            first_off >= BOOT_CLASS_STARTS[idx128] as usize
                && first_off
                    < BOOT_CLASS_STARTS[idx128] as usize + BOOT_CLASS_USABLE[idx128] as usize,
            "128B boot block outside its dedicated mini-slab"
        );
        assert!(
            other_off >= BOOT_CLASS_STARTS[idx64] as usize
                && other_off
                    < BOOT_CLASS_STARTS[idx64] as usize + BOOT_CLASS_USABLE[idx64] as usize,
            "64B boot block outside its dedicated mini-slab"
        );
    }
    fill(first, 128, 0xa5);
    // SAFETY: `other` came from `ALLOC` with `other_layout`.
    unsafe { ALLOC.dealloc(other, other_layout) };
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
fn single_threaded_pool_hot_cache_overflow_flush_and_foreign_free() {
    // Exercise `st_allocate_in`, `st_release_in`, hot LIFO reuse, hot-cache
    // overflow to slab pages, foreign slab handoff, and `flush_hot_free_in`
    // on a private `Pool` instance so this test is 100% parallel-safe and
    // Miri-clean without toggling the global `SINGLE_THREADED` flag.
    let pool_id = NEXT_THREAD_ID.fetch_add(1, Ordering::Relaxed);
    let pool = Pool::with_id(pool_id, BOOT_ROLE_OTHER);
    let idx64 = class_index(64).expect("64B class");
    let limit = usize::from(HOT_CACHE_LIMITS[idx64]);
    assert!((16..=HOT_CACHE_MAX_BLOCKS).contains(&limit));

    // Allocate more blocks than `hot_free` can cache, fill patterns, then
    // free all of them so both hot-cache push and slow-path backing free run.
    let total = limit + 32;
    let mut blocks = Vec::with_capacity(total);
    for i in 0..total {
        // SAFETY: `pool` is exclusively owned by this test.
        let b = unsafe { st_allocate_in(&pool, idx64) };
        assert!(!b.is_null());
        assert_eq!(b as usize % 64, 0);
        fill(b, 64, (i & 0xff) as u8);
        blocks.push((b, (i & 0xff) as u8));
    }
    for &(b, byte) in &blocks {
        check_fill(b, 64, byte);
        // SAFETY: `b` was allocated from `pool` with class `idx64`.
        unsafe { st_release_in(&pool, idx64, b) };
    }
    assert_eq!(usize::from(pool.hot_count[idx64].get()), limit);

    // LIFO pop from `hot_free` returns the exact last-cached blocks in
    // reverse order before touching `free_pages` or `bump_page`.
    // SAFETY: `pool` is exclusively owned by this test.
    let popped = unsafe { st_allocate_in(&pool, idx64) };
    assert_eq!(popped, blocks[limit - 1].0);
    assert_eq!(usize::from(pool.hot_count[idx64].get()), limit - 1);
    // SAFETY: `popped` belongs to `pool` with class `idx64`.
    unsafe { st_release_in(&pool, idx64, popped) };

    // Free a foreign slab block (owned by a different thread) through
    // `st_release_in` and verify `flush_hot_free_in` returns it cleanly via
    // its page's atomic remote list without corrupting `pool`.
    let foreign_layout = layout(64, 16);
    let foreign_addr = std::thread::spawn(move || {
        // SAFETY: test-only allocation transferred to parent for freeing.
        unsafe { ALLOC.alloc(foreign_layout) as usize }
    })
    .join()
    .expect("foreign alloc thread");
    let foreign = foreign_addr as *mut u8;
    assert!(!foreign.is_null());
    // SAFETY: `foreign` is a live class `idx64` block; `st_release_in`
    // routes it cleanly to its owning page's remote list (directly on
    // overflow or upon `flush_hot_free_in`).
    unsafe {
        st_release_in(&pool, idx64, foreign);
        flush_hot_free_in(&pool);
    }
    assert_eq!(pool.hot_count[idx64].get(), 0);
    assert!(pool.hot_free[idx64].get().is_null());

    // Return the test pool's retained empty/bump pages to System so Miri
    // reports zero leaks.
    let mut page = pool.classes[idx64].pages.get();
    while !page.is_null() {
        // SAFETY: `page` is owned by `pool` and all blocks were freed above.
        unsafe {
            let next = (*page).next;
            assert_eq!((*page).live, 0);
            System.dealloc(page.cast::<u8>(), page_layout());
            page = next;
        }
    }
    for i in 0..pool.empty_len.get() {
        // SAFETY: every entry in `pool.empty` came from `System.alloc(page_layout())`.
        unsafe { System.dealloc(pool.empty[i].get().cast::<u8>(), page_layout()) };
    }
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
