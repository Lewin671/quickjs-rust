//! Installation of observer-free constant public class-field segments.
//!
//! Admission completes before mutation. Only ordinary storage with
//! configurable existing descriptors is admitted; every other receiver keeps
//! the sequential DefineOwnProperty path. No JavaScript runs under the borrow.

use crate::{JsString, Property, Value};

use super::ObjectRef;

use crate::value::layout::{FieldPlans, MutStore};
use std::cell::RefCell;
type Plan = RefCell<FieldPlans>;

fn define_field(store: &mut MutStore<'_>, key: &JsString, value: &Value, plan: &Plan) -> bool {
    if let Some(recipe) = plan.borrow().single.as_ref()
        && store.apply_append_recipe_ref(recipe, value)
    {
        return recipe.is_index();
    }
    let before = store.version();
    let slot = store.len();
    let lease = key.intern_property_key_lease(store.domain());
    let added = store.define_key(&lease, Property::enumerable(value.clone()), false);
    if added && store.domain().ic_policy().enabled {
        plan.borrow_mut().single = store.append_recipe(before, slot);
    }
    added && lease.array_index().is_some()
}
fn ordinary(object: &ObjectRef) -> bool {
    object.named_kind() == Some(0) && object.is_extensible()
}
fn special(key: &JsString) -> bool {
    key.eq_str("globalThis")
}
impl ObjectRef {
    /// One initialized field is published only after its initializer completes.
    pub(crate) fn install_shared_class_field(
        &self,
        key: &JsString,
        value: &Value,
        plan: &Plan,
    ) -> bool {
        if !ordinary(self) || special(key) {
            return false;
        }
        let outcome = self.0.properties.with_mut(|store| {
            // A recipe guard also proves absence; only the cold path probes by key.
            if let Some(recipe) = plan.borrow().single.as_ref()
                && store.apply_append_recipe_ref(recipe, value)
            {
                return Some(recipe.is_index());
            }
            if store.contains_js_string(key) {
                return None;
            }
            Some(define_field(store, key, value, plan))
        });
        if let Some(is_index) = outcome {
            self.note_cached_append(is_index);
            true
        } else {
            false
        }
    }
    /// Only observer-free primitive segments may share a borrow/reservation.
    /// Values are filled in source order before the final segment is published.
    pub(crate) fn install_constant_class_fields<'a>(
        &self,
        fields: impl ExactSizeIterator<Item = (&'a JsString, &'a Value, &'a Plan)> + Clone,
    ) -> bool {
        if !ordinary(self) {
            return false;
        }
        let Some((_, _, first)) = fields.clone().next() else {
            return true;
        };
        let added_indices = self.0.properties.with_mut(|store| {
            if let Some(segment) = first.borrow().segment.as_ref()
                && let Some(indices) = store
                    .apply_append_batch(segment, fields.clone().map(|(_, value, _)| value.clone()))
            {
                return Some(indices);
            }
            if fields.clone().any(|(key, _, _)| special(key)) || store.any_non_configurable() {
                return None;
            }
            let width = fields.len();
            let start = store.len();
            let before = store.version();
            store.reserve(width);
            let mut indices = 0usize;
            for (key, value, plan) in fields {
                if define_field(store, key, value, plan) {
                    indices += 1;
                }
            }
            if store.domain().ic_policy().enabled {
                first.borrow_mut().segment = store.append_batch_recipe(before, start, width);
            }
            Some(indices)
        });
        if let Some(indices) = added_indices {
            if indices > 0 {
                self.0
                    .index_property_count
                    .set(self.0.index_property_count.get() + indices as u32);
            }
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::{JsString, ObjectRef, Property, Value};
    use std::cell::RefCell;

    #[test]
    fn declines_without_mutation_for_descriptor_boundaries() {
        let domain = crate::property::atom::AtomDomain::new();
        let a = JsString::from("a");
        let b = JsString::from("b");
        let value = Value::number(2.0);
        let plan_a = RefCell::default();
        let plan_b = RefCell::default();
        let fields = [(&a, &value, &plan_a), (&b, &value, &plan_b)];
        let object = ObjectRef::new(HashMap::new(), &domain);
        let mut fixed = Property::enumerable(Value::number(1.0));
        fixed.configurable = false;
        object.define_property("b".into(), fixed);
        assert!(!object.install_constant_class_fields(fields.into_iter()));
        assert!(!object.has_own_property("a"));
        assert_eq!(object.get("b"), Some(Value::number(1.0)));
    }

    #[test]
    fn duplicates_keep_slots_and_invalidate_cached_layouts() {
        let domain = crate::property::atom::AtomDomain::new();
        let object = ObjectRef::new(HashMap::new(), &domain);
        let key = JsString::from("0");
        let first = Value::number(1.0);
        let last = Value::number(2.0);
        let layout = object.layout_revision();
        let plan_a = RefCell::default();
        let plan_b = RefCell::default();
        assert!(object.install_constant_class_fields(
            [(&key, &first, &plan_a), (&key, &last, &plan_b)].into_iter()
        ));
        assert_eq!(object.get("0"), Some(last));
        assert_eq!(object.0.index_property_count.get(), 1);
        assert_ne!(object.layout_revision(), layout);
    }
}

#[cfg(test)]
mod segment_tests {
    use super::*;
    use std::collections::HashMap;
    #[test]
    fn hot_segment_publishes_ordered_live_values_and_counts_numeric_keys() {
        let domain = crate::property::atom::AtomDomain::new();
        let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
        let keys: [JsString; 3] = ["a".into(), "b".into(), "0".into()];
        let plans: [Plan; 3] = std::array::from_fn(|_| RefCell::default());
        let values = [Value::number(1.0), Value::number(2.0), Value::number(3.0)];
        let first = ObjectRef::new(HashMap::new(), &domain);
        let fields = || {
            keys.iter()
                .zip(values.iter())
                .zip(plans.iter())
                .map(|((k, v), p)| (k, v, p))
        };
        assert!(first.install_constant_class_fields(fields()));
        assert!(plans[0].borrow().segment.is_some());
        let second = ObjectRef::new(HashMap::new(), &domain);
        assert!(second.install_constant_class_fields(fields()));
        assert_eq!(second.layout_revision(), first.layout_revision());
        assert_eq!(second.own_property_names(), vec!["0", "a", "b"]);
        assert_eq!(second.0.index_property_count.get(), 1);
        assert_eq!(second.get("a"), Some(Value::number(1.0)));
        assert_eq!(second.get("0"), Some(Value::number(3.0)));
        second.freeze();
        assert!(!second.install_constant_class_fields(fields()));
        assert_eq!(second.get("0"), Some(Value::number(3.0)));
    }
}
