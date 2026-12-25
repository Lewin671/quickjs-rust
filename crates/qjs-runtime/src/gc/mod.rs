//! Safe-Rust Bacon-Rajan trial-deletion backup cycle collector and ephemeron solver.
//!
//! Reference counting (`Rc`) reclaims acyclic values immediately on last-owner drop.
//! Cycle-capable heap allocations (including [`RealmState`]) register non-owning
//! `Weak` handles in [`GcWeakLists`] on [`AtomDomain`]. At explicit GC calls
//! (`Runtime::collect_garbage`, `$262.gc()`), quiescent turn/job boundaries once
//! allocation debt exceeds the live-proportional threshold (floor
//! [`AUTO_GC_MIN_DEBT_THRESHOLD`]), or orphan teardown when the last
//! [`RuntimeServices`] handle drops:
//!
//! 1. Live registered roots are upgraded and transitively expanded strictly
//!    within `group.atoms()` across all shared `Rc` edges into a deduplicated
//!    snapshot, recording `trial_count = strong_count - 1`. Foreign-domain
//!    values, realms, IC clones, and template entries are never crossed.
//! 2. Physical owning edges (including conditional `WeakMap` entry values)
//!    decrement target `trial_count`s.
//! 3. Nodes with `trial_count > 0` are externally rooted (Rust stack locals,
//!    host `Value`s, `kept_alive`, active `Realm`s, queued jobs).
//! 4. Strong semantic edges and linear-time `WeakMap` ephemeron waiters mark all
//!    reachable nodes in $O(V + E)$ time.
//! 5. Unmarked nodes are unreachable garbage cycles: dead `WeakMap` entries are
//!    swept, outgoing edges on all unmarked nodes (including unreachable
//!    [`RealmState`]s and their intrinsic cycles) are severed while pinned by
//!    the snapshot, and the snapshot is released iteratively.
//! 6. On normal collection, dead `WeakSet` entries and `FinalizationRegistry`
//!    cells are swept, queuing `PromiseJob::FinalizationCleanup` jobs for live
//!    registries without running JS synchronously inside collection.
//!
//! ## Runtime / Realm Teardown Contract
//!
//! [`RuntimeGroup`] tracks the number of live [`RuntimeServices`] owners
//! (`Runtime`, `Realm`, `HostRoot`, `EvalOutcome`). While `live_services > 0`
//! (including while a host callback retains a `Realm` clone), realms keep full
//! semantics. When the last owner drops (`live_services == 0`),
//! [`RuntimeGroup::teardown_when_orphaned`] clears `kept_alive` and
//! `promise_jobs`, tears down each realm's global environment (emptying global
//! object own properties while preserving its prototype, clearing global
//! declarative/lexical bindings and realm-owned runtime caches), detaches
//! dead-domain IC/shape/template caches from bound [`Bytecode`]s (via bounded
//! `WeakBucket` lists pruned starting at 4096), demotes `ModuleGraph` cached
//! namespaces to weak handles (preserving namespace identity on cross-runtime
//! calls), and runs [`collect_cycles_and_sweep_orphaned`]:
//!
//! - With no surviving host `Value`s, every `RealmState`, intrinsic cycle, and
//!   heap cycle is severed immediately, leaving zero live `RealmState` and
//!   `AtomDomain` allocations.
//! - Any host-held heap `Value` (`Object`, `Array`, `Function`, `Proxy`, `Map`,
//!   `Set`) outliving its `Runtime`/`Realm` remains memory-safe, keeps its own
//!   data and prototype chain, and may still be called: syntax and realm
//!   intrinsics (literals, spread, `for-of`, destructuring, generators,
//!   `async`/`await`, classes, templates) keep working, except that explicit
//!   global identifier references throw `ReferenceError` and `globalThis` as
//!   an identifier is gone (`typeof globalThis === "undefined"`). Non-primitive
//!   external roots are armed with `orphan_sweep` on `*Data::drop` (zero
//!   overhead on normal `Value::drop`), reclaiming the remaining subgraph,
//!   `RealmState`, and `AtomDomain` when the final acyclic host handle drops.
//!   Cross-runtime references to orphaned domains (including foreign-domain
//!   self-cycles) are also swept when the referencing runtime collects or tears
//!   down.
//! - **Known limits:**
//!   - Directly host-held values that are self-cyclic without going through a
//!     global (e.g. `class K { static s = K }` or `var o = {}; o.self = o; o`
//!     retained past `Runtime::drop`) never reach `*Data::drop` when dropped
//!     (avoiding `Drop` on the `Rc` wrappers on the hot path); drop them before
//!     `Runtime` for deterministic reclamation.
//!   - A `Realm::global_this()` handle held past `Runtime::drop` keeps its
//!     domain alive through `global -> prototype chain -> intrinsics ->
//!     RealmState -> global` (since `RealmState.global_this` stays a plain
//!     `Option<ObjectRef>` without `RefCell` to avoid hot-path borrow overhead);
//!     drop `Realm::global_this()` before `Runtime`.
//!   - A host callback capturing a `Realm` clone (e.g. an interrupt handler or
//!     module resolver) keeps `live_services > 0` until cleared or dropped.
//!
//!   Primitive `String`s and `Symbol`s never pin `RealmState` and drop via `Rc`.

mod collect;
mod node;
mod registry;
mod visitor;
mod weak_sweep;

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

use crate::property::atom::AtomDomain;

use node::GcNode;
use registry::INITIAL_PRUNE_THRESHOLD;

pub(crate) use collect::{
    collect_cycles_and_sweep, collect_cycles_and_sweep_orphaned, sweep_orphaned_domain,
};
#[cfg(test)]
pub(crate) use registry::AUTO_GC_MIN_DEBT_THRESHOLD;
pub(crate) use registry::GcWeakLists;
pub(crate) use visitor::GcVisitor;

/// Packed 64-bit GC node identity: `(tag << 56) | addr`.
///
/// User-space pointers on 64-bit platforms occupy at most 56 bits (48-bit VA
/// on x86_64/arm64, 52/56-bit with LA57/PAC), so packing `(tag, addr)` into a
/// single `u64` halves `GcIdentityMap` key storage and hashes in one SplitMix64
/// finalizer.
type GcId = u64;

#[inline(always)]
fn pack_gc_id((tag, addr): (u8, usize)) -> GcId {
    debug_assert_eq!((addr as u64) >> 56, 0, "GC pointer exceeds 56 bits");
    (u64::from(tag) << 56) | (addr as u64)
}

/// Fast avalanche hasher for packed 64-bit `GcId` node identities.
///
/// Heap allocations from `SizeClassAllocator` are aligned to 32–64 bytes, so a
/// plain multiply-only hash leaves the low bucket bits constant across slabs.
/// SplitMix64 mixes the shifted pointer bits into both `hashbrown`'s low bucket
/// bits and top H2 tag bits, avoiding alignment-driven probe clusters.
#[derive(Default)]
struct GcIdHasher {
    state: u64,
}

impl Hasher for GcIdHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state = self
                .state
                .wrapping_mul(0x517c_c1b7_2722_0a95)
                .wrapping_add(u64::from(byte));
        }
    }

    #[inline(always)]
    fn write_u64(&mut self, value: u64) {
        let mut x = value.rotate_right(5);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        self.state = x ^ (x >> 31);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.state
    }
}

type GcIdentityMap<V> = HashMap<GcId, V, BuildHasherDefault<GcIdHasher>>;

struct SnapshotEntry {
    identity: GcId,
    node: GcNode,
    in_degree: usize,
    trial_count: usize,
    marked: bool,
}

/// RAII wrapper ensuring every visited inline-slotted `GcNode` resets its
/// `gc_slot` back to `GC_SLOT_UNVISITED` on normal exit or unwind.
struct SnapshotNodes(Vec<SnapshotEntry>);

impl Drop for SnapshotNodes {
    fn drop(&mut self) {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        for entry in &self.0 {
            entry.node.set_inline_gc_slot(unvisited);
        }
    }
}

impl std::ops::Deref for SnapshotNodes {
    type Target = Vec<SnapshotEntry>;
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SnapshotNodes {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

enum VisitorAction<'a> {
    Discover {
        nodes: &'a mut Vec<SnapshotEntry>,
        index_map: &'a mut GcIdentityMap<usize>,
        foreign_domains: &'a mut Vec<AtomDomain>,
    },
    TrialDelete {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a GcIdentityMap<usize>,
    },
    MarkStrong {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a GcIdentityMap<usize>,
        mark_queue: &'a mut VecDeque<usize>,
    },
}
