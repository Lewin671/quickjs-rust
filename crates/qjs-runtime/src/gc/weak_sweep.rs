//! Step 7 of cycle collection: sweep dead `WeakSet` / `WeakMap` entries and
//! collect live `FinalizationRegistry` handles that need cleanup jobs queued.

use super::{GcWeakLists, INITIAL_PRUNE_THRESHOLD};
use crate::value::{ObjectWeakRef, teardown};

pub(super) fn sweep_weak_collections_and_collect_registries(
    gc: &GcWeakLists,
) -> Vec<ObjectWeakRef> {
    {
        let mut ws_bucket = gc.weak_sets.borrow_mut();
        ws_bucket.items.retain(|weak| {
            let Some(obj) = weak.upgrade() else {
                return false;
            };
            obj.with_weak_set_mut(|slots| slots.sweep_dead());
            true
        });
        ws_bucket.prune_at = ws_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut wm_pending = Vec::new();
        let mut wm_bucket = gc.weak_maps.borrow_mut();
        wm_bucket.items.retain(|weak| {
            let Some(obj) = weak.upgrade() else {
                return false;
            };
            obj.with_weak_map_mut(|slots| slots.sweep_dead(&mut wm_pending));
            true
        });
        wm_bucket.prune_at = wm_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
        drop(wm_bucket);
        if !wm_pending.is_empty() {
            teardown::release(wm_pending);
        }
    }

    let mut registries_to_enqueue: Vec<ObjectWeakRef> = Vec::new();
    {
        let mut fr_bucket = gc.finalization_registries.borrow_mut();
        fr_bucket.items.retain(|weak| {
            let Some(fr) = weak.upgrade() else {
                return false;
            };
            let should_enqueue = fr
                .with_finalization_registry_mut(|slots| {
                    let mut has_dead_target = false;
                    for cell in &mut slots.cells {
                        if cell
                            .unregister_token
                            .as_ref()
                            .is_some_and(|token| !token.is_alive())
                        {
                            cell.unregister_token = None;
                        }
                        if cell
                            .target
                            .as_ref()
                            .is_some_and(|target| !target.is_alive())
                        {
                            cell.target = None;
                        }
                        if cell.target.is_none() {
                            has_dead_target = true;
                        }
                    }
                    if has_dead_target && !slots.cleanup_queued {
                        slots.cleanup_queued = true;
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if should_enqueue {
                registries_to_enqueue.push(fr.downgrade());
            }
            true
        });
        fr_bucket.prune_at = fr_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    registries_to_enqueue
}
