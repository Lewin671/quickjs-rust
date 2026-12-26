//! An object's side of `value::teardown`: its data property values are the
//! children a chain runs through.

use super::{ObjectData, ObjectRef};
use crate::value::{Value, heap_rc::HeapRc, teardown};

impl ObjectRef {
    pub(crate) fn is_last_reference(&self) -> bool {
        HeapRc::strong_count(&self.0) == 1
    }

    /// Drops this reference; when it was the last, the object's own
    /// children go onto `pending` first.
    pub(in crate::value) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = HeapRc::into_inner(self.0) {
            data.properties.get_mut().defer_children(pending);
            if let Some(cold) = data.cold.take() {
                cold.release_into(pending);
            }
        }
    }
}

impl ObjectData {
    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        let domain = self.properties.get_mut().domain().clone();
        self.properties.get_mut().clear_cycle_edges(&mut pending);
        if let Some(cold) = self.cold.get_mut() {
            cold.clear_cycle_edges(&mut pending);
        }
        if !pending.is_empty() {
            teardown::release(pending);
        }
        crate::gc::sweep_orphaned_domain(&domain);
    }
}

impl Drop for ObjectData {
    fn drop(&mut self) {
        if self.flag(super::flags::ORPHAN_SWEEP)
            || (!self.flag(super::flags::GC_REGISTERED)
                && self
                    .properties
                    .get_mut()
                    .domain()
                    .gc()
                    .should_drop_unregistered_orphaned())
        {
            self.drop_orphaned();
            return;
        }
        let mut pending = Vec::new();
        self.properties.get_mut().defer_children(&mut pending);
        if let Some(cold) = self.cold.take() {
            cold.release_into(&mut pending);
        }
        if !pending.is_empty() {
            teardown::release(pending);
        }
    }
}
