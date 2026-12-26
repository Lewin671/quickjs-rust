//! Bacon-Rajan trial-deletion cycle collector, ephemeron solver, and orphan domain teardown.

use std::{cell::RefCell, collections::VecDeque, rc::Weak};

use crate::{
    Value,
    context::RuntimeGroup,
    function::FunctionWeakRef,
    promise::PromiseJob,
    property::atom::AtomDomain,
    proxy::ProxyWeakRef,
    value::{ArrayWeakRef, MapWeakRef, ObjectWeakRef, SetWeakRef, teardown},
};

use super::{
    GcIdentityMap, GcVisitor, SnapshotNodes, VisitorAction,
    node::GcNode,
    pack_gc_id,
    registry::{
        BusyGuard, INITIAL_PRUNE_THRESHOLD, OrphanRoot, WEIGHT_ARRAY, WEIGHT_CONTAINER,
        WEIGHT_FUNCTION, WEIGHT_OBJECT, WeakBucket, compute_next_debt_threshold,
        compute_next_sync_live_threshold, weighted_live_score,
    },
    visitor::push_unique_seed,
    weak_sweep,
};

/// Runs a full trial-deletion + ephemeron garbage collection pass across `group`.
/// Returns the number of unreachable primary JS / binding nodes reclaimed.
pub(crate) fn collect_cycles_and_sweep(group: &RuntimeGroup) -> usize {
    let mut visited_domains = Vec::new();
    collect_cycles_and_sweep_inner(group, false, &mut visited_domains)
}

/// Runs a teardown collection pass when no embedder `Runtime`, `Realm`,
/// `HostRoot`, or `EvalOutcome` remains for `group`. Tears down each realm's
/// global environment before trial deletion so host-held values extracted from
/// globals (or `Realm::global_this()`) are no longer pinned by the realm and
/// reclaim on drop; any surviving acyclic external roots are armed so dropping
/// the last handle runs [`sweep_orphaned_domain`] from `*Data::drop`.
pub(crate) fn collect_cycles_and_sweep_orphaned(group: &RuntimeGroup) -> usize {
    let mut visited_domains = Vec::new();
    collect_cycles_and_sweep_inner(group, true, &mut visited_domains)
}

/// Invoked from the cold `*Data::drop` path of a host-held `Value` that outlived
/// its `Runtime`/`Realm` once its `Rc` count reaches zero.
#[cold]
#[inline(never)]
pub(crate) fn sweep_orphaned_domain(domain: &AtomDomain) {
    let gc = domain.gc();
    if gc.is_busy() {
        return;
    }
    let Some(group) = domain.runtime_group_if_live() else {
        return;
    };
    if group.live_services() != 0 {
        return;
    }
    // O(1) amortized guard: if another previously-armed external root still has
    // more strong references than its recorded internal edges, at least one
    // host handle still pins the domain, so defer the final sweep until the
    // last external root drops instead of running O(N^2) passes.
    if let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
        while let Some(last) = roots.last() {
            if last.handle.strong_count() > last.internal_refs {
                return;
            }
            roots.pop();
        }
    }
    group.teardown_when_orphaned();
}

#[cold]
fn sweep_orphaned_foreign_domains(
    foreign_domains: Vec<AtomDomain>,
    visited_domains: &mut Vec<usize>,
) {
    for foreign in foreign_domains {
        let id = foreign.identity_ptr();
        if visited_domains.contains(&id) || foreign.gc().is_busy() {
            continue;
        }
        let Some(foreign_group) = foreign.runtime_group_if_live() else {
            continue;
        };
        if foreign_group.live_services() != 0 {
            continue;
        }
        foreign_group.mark_orphaned();
        foreign_group.clear_kept_objects();
        foreign_group.clear_promise_jobs();
        collect_cycles_and_sweep_inner(&foreign_group, true, visited_domains);
    }
}

fn collect_cycles_and_sweep_inner(
    group: &RuntimeGroup,
    arm_orphan_roots: bool,
    visited_domains: &mut Vec<usize>,
) -> usize {
    let atoms = group.atoms();
    let gc = atoms.gc();
    if gc.busy.replace(true) {
        return 0;
    }
    let _busy_guard = BusyGuard(&gc.busy);
    visited_domains.push(atoms.identity_ptr());
    gc.allocation_debt.set(0);
    group.set_sync_gc_pending(false);
    if arm_orphan_roots {
        #[cfg(test)]
        gc.orphan_collections
            .set(gc.orphan_collections.get().saturating_add(1));
        crate::diagnostics::count!(gc_orphan_collections);
    } else {
        #[cfg(test)]
        gc.normal_collections
            .set(gc.normal_collections.get().saturating_add(1));
        crate::diagnostics::count!(gc_normal_collections);
    }

    let early_orphan_teardown = arm_orphan_roots && !group.has_other_orphaned_groups();

    // Release cached shape transitions whose only strong reference is the LRU cache
    // so any Symbol keys held solely by dead shapes drop before snapshotting.
    // (`early_orphan_teardown` runs this right after tearing down realm globals.)
    if !early_orphan_teardown {
        atoms.sweep_unused_retained_layouts();
    }

    let mut foreign_domains: Vec<AtomDomain> = Vec::new();
    let mut deferred_teardown: Vec<Value> = Vec::new();

    // On orphan teardown (`live_services == 0`), when no *other* orphaned live
    // `RuntimeGroup` exists on this thread, there is no orphaned foreign domain
    // to discover across edges. Clear domain caches and tear down each realm's
    // global environment *before* snapshotting the weak buckets so acyclic
    // global trees drop directly via `Rc` instead of entering `nodes`/`index_map`.
    // When another orphaned group exists on this thread, skip early teardown
    // and execute the full pre-D1 discovery order across all 34 `GcNode` kinds.
    if early_orphan_teardown {
        {
            let mut caches = gc.bound_caches.borrow_mut();
            for entry in caches.items.drain(..) {
                entry.clear_for_domain(atoms);
            }
            caches.prune_at = INITIAL_PRUNE_THRESHOLD;
        }
        {
            let mut shapes = gc.object_shapes.borrow_mut();
            for weak in shapes.items.drain(..) {
                if let Some(shape) = weak.upgrade() {
                    shape.clear_for_domain(atoms);
                }
            }
            shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
        }
        let mut live_realms = Vec::new();
        {
            let mut bucket = gc.realms.borrow_mut();
            bucket.items.retain(|weak| {
                let Some(realm) = weak.upgrade() else {
                    return false;
                };
                live_realms.push(realm);
                true
            });
        }
        for realm in &live_realms {
            realm.teardown_global_environment(&mut deferred_teardown);
        }
        drop(live_realms);
        if !deferred_teardown.is_empty() {
            teardown::release(std::mem::take(&mut deferred_teardown));
        }
        atoms.sweep_unused_retained_layouts();
    }

    // 1. Upgrade live registered weak handles and compact dead buckets first so
    //    `nodes` can be pre-sized in one allocation (and skipped entirely when
    //    zero primary allocations remain).
    fn collect_bucket_seeds<W, T>(
        bucket: &RefCell<WeakBucket<W>>,
        weight: (u32, u32),
        mut upgrade: impl FnMut(&W) -> Option<T>,
        mut wrap: impl FnMut(T) -> GcNode,
        out: &mut Vec<GcNode>,
    ) -> usize {
        let mut bucket = bucket.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = upgrade(weak) else {
                return false;
            };
            out.push(wrap(v));
            true
        });
        let live = bucket.items.len();
        bucket.last_live = live;
        bucket.prune_at = live.saturating_add(live / 2).max(INITIAL_PRUNE_THRESHOLD);
        weighted_live_score(live, weight.0, weight.1)
    }
    fn compact_bucket_after_reclaim<W>(
        bucket: &RefCell<WeakBucket<W>>,
        weight: (u32, u32),
        mut is_alive: impl FnMut(&W) -> bool,
    ) -> usize {
        let mut bucket = bucket.borrow_mut();
        bucket.items.retain(&mut is_alive);
        let live = bucket.items.len();
        bucket.last_live = live;
        bucket.prune_at = live.saturating_add(live / 2).max(INITIAL_PRUNE_THRESHOLD);
        weighted_live_score(live, weight.0, weight.1)
    }
    let mut primary_seeds: Vec<GcNode> = Vec::new();
    let mut live_primary_score = 0usize;
    live_primary_score += collect_bucket_seeds(
        &gc.objects,
        WEIGHT_OBJECT,
        ObjectWeakRef::upgrade,
        GcNode::Object,
        &mut primary_seeds,
    );
    live_primary_score += collect_bucket_seeds(
        &gc.arrays,
        WEIGHT_ARRAY,
        ArrayWeakRef::upgrade,
        GcNode::Array,
        &mut primary_seeds,
    );
    live_primary_score += collect_bucket_seeds(
        &gc.functions,
        WEIGHT_FUNCTION,
        FunctionWeakRef::upgrade,
        GcNode::Function,
        &mut primary_seeds,
    );
    live_primary_score += collect_bucket_seeds(
        &gc.proxies,
        WEIGHT_CONTAINER,
        ProxyWeakRef::upgrade,
        GcNode::Proxy,
        &mut primary_seeds,
    );
    live_primary_score += collect_bucket_seeds(
        &gc.maps,
        WEIGHT_CONTAINER,
        MapWeakRef::upgrade,
        GcNode::Map,
        &mut primary_seeds,
    );
    live_primary_score += collect_bucket_seeds(
        &gc.sets,
        WEIGHT_CONTAINER,
        SetWeakRef::upgrade,
        GcNode::Set,
        &mut primary_seeds,
    );
    let _ = collect_bucket_seeds(
        &gc.realms,
        WEIGHT_CONTAINER,
        Weak::upgrade,
        GcNode::Realm,
        &mut primary_seeds,
    );

    let mut reclaimed = 0usize;
    if primary_seeds.is_empty() {
        if arm_orphan_roots {
            if !early_orphan_teardown {
                {
                    let mut caches = gc.bound_caches.borrow_mut();
                    for entry in caches.items.drain(..) {
                        entry.clear_for_domain(atoms);
                    }
                    caches.prune_at = INITIAL_PRUNE_THRESHOLD;
                }
                {
                    let mut shapes = gc.object_shapes.borrow_mut();
                    for weak in shapes.items.drain(..) {
                        if let Some(shape) = weak.upgrade() {
                            shape.clear_for_domain(atoms);
                        }
                    }
                    shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
                }
            }
            if let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
                roots.clear();
            }
            gc.set_orphaned(true);
            gc.debt_threshold.set(compute_next_debt_threshold(0));
            gc.retained_live_estimate.set(0);
            let (next_sync, next_streak) =
                compute_next_sync_live_threshold(0, 0, gc.sync_live_threshold.get(), 0);
            gc.sync_live_threshold.set(next_sync);
            gc.low_yield_sync_sweeps.set(next_streak);
            group.prune_dead_realms();
            drop(_busy_guard);
            return 0;
        }
        gc.debt_threshold.set(compute_next_debt_threshold(0));
        gc.retained_live_estimate.set(0);
        let (next_sync, next_streak) =
            compute_next_sync_live_threshold(0, 0, gc.sync_live_threshold.get(), 0);
        gc.sync_live_threshold.set(next_sync);
        gc.low_yield_sync_sweeps.set(next_streak);
        group.prune_dead_realms();
    } else {
        let initial_cap = primary_seeds.len().saturating_mul(2);
        let mut nodes = SnapshotNodes(Vec::with_capacity(initial_cap));
        let mut index_map: GcIdentityMap<usize> = GcIdentityMap::default();
        for seed in primary_seeds {
            push_unique_seed(seed, &mut nodes, &mut index_map);
        }

        // Transitively discover all reachable GcNodes (BindingCells, ScopeLeases, Accessors, etc.)
        // while accumulating exact physical `in_degree` counts in the same pass.
        let mut cursor = 0;
        while cursor < nodes.len() {
            let current = nodes[cursor].node.clone();
            if early_orphan_teardown {
                match &current {
                    GcNode::Realm(realm) => {
                        realm.teardown_global_environment(&mut deferred_teardown);
                    }
                    GcNode::Bytecode(v) => v.clear_cycle_edges(atoms),
                    GcNode::IcDomainGuard(v) => v.clear_cycle_edges(atoms),
                    GcNode::TemplateCache(_) => {
                        current.clear_cycle_edges(atoms, &mut deferred_teardown);
                    }
                    GcNode::ModuleGraph(v) => {
                        if let Ok(mut graph) = v.try_borrow_mut() {
                            graph.demote_cached_namespaces(&mut deferred_teardown);
                        }
                    }
                    _ => {}
                }
            }
            let mut visitor = GcVisitor {
                domain: atoms,
                action: VisitorAction::Discover {
                    nodes: &mut nodes,
                    index_map: &mut index_map,
                    foreign_domains: &mut foreign_domains,
                },
            };
            current.visit_edges(&mut visitor);
            drop(current);
            cursor += 1;
        }

        let need_trial_delete_pass = arm_orphan_roots && !early_orphan_teardown;
        if need_trial_delete_pass {
            {
                let mut caches = gc.bound_caches.borrow_mut();
                for entry in caches.items.drain(..) {
                    entry.clear_for_domain(atoms);
                }
                caches.prune_at = INITIAL_PRUNE_THRESHOLD;
            }
            {
                let mut shapes = gc.object_shapes.borrow_mut();
                for weak in shapes.items.drain(..) {
                    if let Some(shape) = weak.upgrade() {
                        shape.clear_for_domain(atoms);
                    }
                }
                shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
            }
            for entry in &nodes.0 {
                match &entry.node {
                    GcNode::Realm(realm) => {
                        realm.teardown_global_environment(&mut deferred_teardown);
                    }
                    GcNode::Bytecode(v) => v.clear_cycle_edges(atoms),
                    GcNode::IcDomainGuard(v) => v.clear_cycle_edges(atoms),
                    GcNode::TemplateCache(_) => {
                        entry.node.clear_cycle_edges(atoms, &mut deferred_teardown);
                    }
                    GcNode::ModuleGraph(v) => {
                        if let Ok(mut graph) = v.try_borrow_mut() {
                            graph.demote_cached_namespaces(&mut deferred_teardown);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Release any non-discovered values removed above before measuring
        // `strong_count` so `deferred_teardown` never inflates `trial_count`.
        if !deferred_teardown.is_empty() {
            teardown::release(std::mem::take(&mut deferred_teardown));
        }

        // Record exact external+internal strong count (excluding `nodes`'s single handle),
        // and directly subtract `in_degree` on the single-pass path (`!need_trial_delete_pass`).
        let mut initial_counts: Vec<usize> = if arm_orphan_roots {
            Vec::with_capacity(nodes.len())
        } else {
            Vec::new()
        };
        if need_trial_delete_pass {
            for entry in &mut nodes.0 {
                let strong = entry.node.strong_count();
                debug_assert!(strong >= 1);
                let base = strong - 1;
                entry.trial_count = base;
                initial_counts.push(base);
            }
            // 2. Trial deletion: subtract every physical owning edge inside the snapshot.
            for idx in 0..nodes.len() {
                let current = nodes[idx].node.clone();
                let mut visitor = GcVisitor {
                    domain: atoms,
                    action: VisitorAction::TrialDelete {
                        nodes: &mut nodes,
                        index_map: &index_map,
                    },
                };
                current.visit_edges(&mut visitor);
            }
        } else {
            for entry in &mut nodes.0 {
                let strong = entry.node.strong_count();
                debug_assert!(strong >= 1);
                let base = strong - 1;
                debug_assert!(
                    base >= entry.in_degree,
                    "single-pass in_degree overflow on GC node kind {}",
                    (entry.identity >> 56) as u8
                );
                entry.trial_count = base.saturating_sub(entry.in_degree);
                if arm_orphan_roots {
                    initial_counts.push(base);
                }
            }
        }

        // 3. Seed mark queue with externally rooted nodes (`trial_count > 0`).
        let mut mark_queue: VecDeque<usize> = VecDeque::new();
        let mut new_orphan_roots: Vec<OrphanRoot> = Vec::new();
        for (idx, entry) in nodes.iter_mut().enumerate() {
            if entry.trial_count > 0 {
                entry.marked = true;
                if arm_orphan_roots && let Some(handle) = entry.node.arm_orphan_sweep() {
                    let internal_refs = initial_counts[idx].saturating_sub(entry.trial_count);
                    new_orphan_roots.push(OrphanRoot {
                        handle,
                        internal_refs,
                    });
                }
                mark_queue.push_back(idx);
            }
        }
        if arm_orphan_roots && let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
            *roots = new_orphan_roots;
        }

        // 4. Strong reachability + O(V + E) linear-time Ephemeron fixed-point solver.
        if !mark_queue.is_empty() {
            let mut ephemeron_waiters: GcIdentityMap<Vec<usize>> = GcIdentityMap::default();
            while let Some(idx) = mark_queue.pop_front() {
                let node_id = nodes[idx].identity;
                if let Some(waiting_values) = ephemeron_waiters.remove(&node_id) {
                    for val_idx in waiting_values {
                        if !nodes[val_idx].marked {
                            nodes[val_idx].marked = true;
                            mark_queue.push_back(val_idx);
                        }
                    }
                }

                let current = nodes[idx].node.clone();
                if let GcNode::Object(ref obj) = current
                    && obj.is_weak_map()
                {
                    obj.with_weak_map(|slots| {
                        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
                        for (weak_key, val) in slots.entries_iter() {
                            let val_slot = crate::value::WeakTarget::value_gc_slot(val);
                            if val_slot == unvisited {
                                continue;
                            }
                            let val_idx = val_slot as usize;
                            if nodes[val_idx].marked || !weak_key.is_alive() {
                                continue;
                            }
                            let key_slot = weak_key.gc_slot();
                            if key_slot != unvisited {
                                let key_idx = key_slot as usize;
                                if nodes[key_idx].marked {
                                    nodes[val_idx].marked = true;
                                    mark_queue.push_back(val_idx);
                                } else {
                                    let key_id = pack_gc_id(weak_key.identity());
                                    ephemeron_waiters.entry(key_id).or_default().push(val_idx);
                                }
                            } else {
                                // Key is alive outside the snapshot (external root).
                                nodes[val_idx].marked = true;
                                mark_queue.push_back(val_idx);
                            }
                        }
                    });
                }

                let mut visitor = GcVisitor {
                    domain: atoms,
                    action: VisitorAction::MarkStrong {
                        nodes: &mut nodes,
                        index_map: &index_map,
                        mark_queue: &mut mark_queue,
                    },
                };
                current.visit_edges(&mut visitor);
            }

            // 5. Sweep dead/unmarked keys from marked WeakMaps before tearing down unmarked nodes.
            for entry in &nodes.0 {
                if entry.marked
                    && let GcNode::Object(ref obj) = entry.node
                    && obj.is_weak_map()
                {
                    obj.with_weak_map_mut(|slots| {
                        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
                        slots.sweep_with_predicate(
                            |weak_key| {
                                let key_slot = weak_key.gc_slot();
                                key_slot == unvisited || nodes[key_slot as usize].marked
                            },
                            &mut deferred_teardown,
                        );
                    });
                }
            }
        }

        // 6. Sever outgoing edges on all unmarked nodes while `nodes` keeps each allocation pinned,
        //    and update the live-proportional auto-GC threshold from surviving tracked allocations.
        #[cfg(feature = "perf-counters")]
        {
            let snapshot_len = nodes.len() as u64;
            crate::diagnostics::update(|counters| counters.gc_snapshot_nodes += snapshot_len);
        }
        let mut surviving_tracked = 0usize;
        for entry in &nodes.0 {
            if entry.marked {
                if entry.node.is_tracked_allocation() {
                    surviving_tracked += 1;
                }
            } else {
                if entry.node.is_primary() {
                    reclaimed += 1;
                }
                entry.node.clear_cycle_edges(atoms, &mut deferred_teardown);
            }
        }
        gc.debt_threshold
            .set(compute_next_debt_threshold(surviving_tracked));

        // Drop snapshot vector and iteratively release any deferred ownership chains.
        drop(nodes);
        drop(index_map);
        if !deferred_teardown.is_empty() {
            teardown::release(deferred_teardown);
        }

        // Compact weak buckets immediately when cycles were reclaimed so their
        // `HeapWeak` tombstones release backing `HeapBox` slabs right away and
        // `retained_live_estimate` reflects the true surviving weighted score.
        let surviving_bucket_score = if reclaimed > 0 {
            compact_bucket_after_reclaim(&gc.objects, WEIGHT_OBJECT, ObjectWeakRef::is_alive)
                + compact_bucket_after_reclaim(&gc.arrays, WEIGHT_ARRAY, ArrayWeakRef::is_alive)
                + compact_bucket_after_reclaim(
                    &gc.functions,
                    WEIGHT_FUNCTION,
                    FunctionWeakRef::is_alive,
                )
                + compact_bucket_after_reclaim(
                    &gc.proxies,
                    WEIGHT_CONTAINER,
                    ProxyWeakRef::is_alive,
                )
                + compact_bucket_after_reclaim(&gc.maps, WEIGHT_CONTAINER, MapWeakRef::is_alive)
                + compact_bucket_after_reclaim(&gc.sets, WEIGHT_CONTAINER, SetWeakRef::is_alive)
        } else {
            live_primary_score
        };
        gc.retained_live_estimate.set(surviving_bucket_score);
        let (next_sync, next_streak) = compute_next_sync_live_threshold(
            live_primary_score,
            surviving_bucket_score,
            gc.sync_live_threshold.get(),
            gc.low_yield_sync_sweeps.get(),
        );
        gc.sync_live_threshold.set(next_sync);
        gc.low_yield_sync_sweeps.set(next_streak);

        // Sweep any cached layouts whose last receiver was part of a reclaimed cycle,
        // and prune dead realm entries from the communicating-realm registry.
        atoms.sweep_unused_retained_layouts();
        group.prune_dead_realms();
    }

    if arm_orphan_roots {
        // No embedder handle can observe WeakSet/WeakMap/FinalizationRegistry
        // cleanup jobs on an orphaned RuntimeGroup; avoid re-queuing jobs.
        // Arm unregistered leaf objects so dropping a host-held leaf after
        // `Runtime` teardown still triggers `sweep_orphaned_domain`.
        gc.set_orphaned(true);
        drop(_busy_guard);
        if !foreign_domains.is_empty() {
            sweep_orphaned_foreign_domains(foreign_domains, visited_domains);
        }
        return reclaimed;
    }

    // 7. Sweep dead WeakSet/WeakMap buckets and enqueue FinalizationRegistry cleanup jobs.
    let registries_to_enqueue = weak_sweep::sweep_weak_collections_and_collect_registries(gc);

    drop(_busy_guard);
    for registry in registries_to_enqueue {
        group.push_promise_job(PromiseJob::FinalizationCleanup { registry });
    }
    if !foreign_domains.is_empty() {
        sweep_orphaned_foreign_domains(foreign_domains, visited_domains);
    }

    reclaimed
}
