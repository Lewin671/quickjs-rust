//! Module Namespace exotic objects (`import * as ns`).
//!
//! A module namespace object exposes the module's exported names as own
//! properties in sorted order, carries `Symbol.toStringTag` "Module", and is
//! sealed: new properties cannot be added, existing ones cannot be reassigned
//! or deleted. Export data descriptors read their value from the module's live
//! binding map when queried.

use crate::{ModuleNamespaceBindings, ObjectRef, Property, Value};

pub(super) fn empty_namespace(
    live_bindings: ModuleNamespaceBindings,
    domain: &crate::property::atom::AtomDomain,
) -> ObjectRef {
    let namespace = ObjectRef::new(std::collections::HashMap::new(), domain);
    let _ = namespace.set_prototype(None);
    namespace.mark_module_namespace_exotic();
    namespace.set_module_namespace_bindings(live_bindings);
    namespace
}

fn sort_namespace_bindings(bindings: &mut [(crate::JsString, Value)]) {
    fn sift_down(slice: &mut [(crate::JsString, Value)], mut root: usize, end: usize) {
        loop {
            let mut child = root * 2 + 1;
            if child >= end {
                break;
            }
            if child + 1 < end && slice[child].0 < slice[child + 1].0 {
                child += 1;
            }
            if slice[root].0 >= slice[child].0 {
                break;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = bindings.len();
    if len <= 1 {
        return;
    }
    for start in (0..len / 2).rev() {
        sift_down(bindings, start, len);
    }
    for end in (1..len).rev() {
        bindings.swap(0, end);
        sift_down(bindings, 0, end);
    }
}

pub(super) fn populate_namespace(
    namespace: &ObjectRef,
    bindings: &mut Vec<(crate::JsString, Value)>,
    realm: &crate::function::Realm,
) {
    sort_namespace_bindings(bindings);
    for (name, value) in bindings.drain(..) {
        // Non-writable + non-configurable so reassignment and deletion of an
        // existing export fail, matching the sealed namespace behavior.
        namespace.define_js_property(&name, Property::data(value, true, false, false));
    }
    // A module namespace carries an own `@@toStringTag` data property "Module"
    // (writable:false, enumerable:false, configurable:false) — unlike the
    // configurable form on ordinary prototypes. The internal slot below also
    // keeps `Object.prototype.toString` reporting "[object Module]".
    if let Some(symbol) = crate::symbol::realm_to_string_tag_symbol(realm) {
        namespace.define_symbol_property(
            symbol,
            Property::data(
                Value::string("Module".to_owned().into()),
                false,
                false,
                false,
            ),
        );
    }
    namespace.set_to_string_tag("Module");
    namespace.prevent_extensions();
}
