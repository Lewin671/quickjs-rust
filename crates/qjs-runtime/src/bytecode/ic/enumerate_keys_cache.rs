//! Polymorphic for-in key list cache guarded by receiver layout and the first
//! prototype's transitive validity cell. Values never participate in this proof.
use crate::value::layout::{LayoutVersion, StructuralDependency};
use crate::{ArrayRef, ObjectRef, Prototype, Value};
use std::{cell::RefCell, fmt, rc::Rc};

const MAX_ENTRIES: usize = 8;

#[derive(Clone, Default)]
pub(in crate::bytecode) struct EnumerateKeysCache(Rc<RefCell<CacheState>>);

#[derive(Default)]
struct CacheState {
    entries: Vec<Entry>,
    next_evict: usize,
}

struct Entry {
    receiver: LayoutVersion,
    validity: Option<StructuralDependency>,
    keys: ArrayRef,
}

impl fmt::Debug for EnumerateKeysCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnumerateKeysCache(..)")
    }
}

impl EnumerateKeysCache {
    pub(in crate::bytecode) fn get(&self, target: &Value) -> Option<ArrayRef> {
        let o = target.as_object()?;
        if !cacheable(o) {
            return None;
        }
        let state = self.0.borrow();
        if state.entries.is_empty() {
            return None;
        }
        o.with_named(|store| {
            for entry in &state.entries {
                if store.matches_version(&entry.receiver)
                    && entry
                        .validity
                        .as_ref()
                        .is_none_or(StructuralDependency::is_valid)
                {
                    return Some(entry.keys.clone());
                }
            }
            None
        })
    }

    pub(in crate::bytecode) fn record(&self, target: &Value, keys: ArrayRef) {
        let Some(entry) = capture(target, keys) else {
            return;
        };
        let mut state = self.0.borrow_mut();
        if let Some(existing) = state
            .entries
            .iter_mut()
            .find(|existing| existing.receiver == entry.receiver)
        {
            *existing = entry;
            return;
        }
        if let Some(stale) = state.entries.iter_mut().find(|existing| {
            !existing.receiver.is_alive()
                || existing
                    .validity
                    .as_ref()
                    .is_some_and(|validity| !validity.is_valid())
        }) {
            *stale = entry;
            return;
        }
        if state.entries.len() < MAX_ENTRIES {
            state.entries.push(entry);
            return;
        }
        let slot = state.next_evict % MAX_ENTRIES;
        state.entries[slot] = entry;
        state.next_evict = (slot + 1) % MAX_ENTRIES;
    }

    pub(in crate::bytecode) fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.entries.clear();
        state.next_evict = 0;
    }
}

fn capture(target: &Value, keys: ArrayRef) -> Option<Entry> {
    let o = target.as_object()?;
    if !cacheable(o) || !o.with_named(|s| s.domain().ic_policy().enabled) {
        return None;
    }
    let mut current = o.prototype_slot();
    let validity = if current.is_some() {
        Some(o.with_named(|s| s.chain_dependency())?)
    } else {
        None
    };
    for _ in 0..64 {
        match current {
            None => {
                return Some(Entry {
                    receiver: o.layout_revision(),
                    validity,
                    keys,
                });
            }
            Some(Prototype::Object(ref node)) if cacheable(node) => current = node.prototype_slot(),
            _ => return None,
        }
    }
    None
}

fn cacheable(o: &ObjectRef) -> bool {
    o.named_kind() == Some(0)
}
