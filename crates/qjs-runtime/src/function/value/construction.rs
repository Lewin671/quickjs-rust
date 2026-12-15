//! Constructor root links are cold metadata with weak prototype identities.
use super::*;
impl Function {
    pub(crate) fn new_instance_receiver(
        &self,
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> ObjectRef {
        self.auxiliary.with_cold_mut(|cold| {
            ObjectRef::with_constructor_layout(&mut cold.receiver_layout, domain, prototype)
        })
    }
}

impl Function {
    /// Direct construction admits an ordinary object or function prototype.
    pub(crate) fn direct_instance_receiver(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<ObjectRef> {
        self.linked_instance_receiver(domain, true)
    }
    /// Own constructor data only. The caller retains full Get for lazy misses/accessors.
    #[inline(always)]
    pub(crate) fn constructor_prototype_data(&self) -> Option<Value> {
        let policy = self.property_domain().ic_policy();
        if policy.enabled
            && let Some(value) = self.auxiliary.with_cold(|cold| {
                let (version, slot) = cold?.constructor_prototype_slot.as_ref()?;
                self.with_named(|store| {
                    let store = store?;
                    store
                        .matches_version(version)
                        .then(|| store.load_guarded_data(*slot))
                        .flatten()
                })
            })
        {
            #[cfg(debug_assertions)]
            if policy.verify {
                let generic = self.own_property("prototype").expect("guarded own data");
                assert!(!generic.is_accessor() && generic.value.same_value(&value));
            }
            crate::diagnostics::count!(property_constructor_prototype_hits);
            return Some(value);
        }
        self.constructor_prototype_data_slow(policy.enabled)
    }
    /// Zero-clone address of this constructor's own non-exotic, non-symbol
    /// `ObjectRef` `"prototype"` data property (populating
    /// `constructor_prototype_slot` on first miss). Returns `None` for
    /// accessors, non-objects, symbols, or exotics so callers fall back to
    /// `constructor_prototype_data`.
    #[inline]
    pub(crate) fn constructor_prototype_object_addr(&self) -> Option<usize> {
        let policy = self.property_domain().ic_policy();
        if policy.enabled
            && let Some(addr) = self.auxiliary.with_cold(|cold| {
                let (version, slot) = cold?.constructor_prototype_slot.as_ref()?;
                self.with_named(|store| {
                    let store = store?;
                    if !store.matches_version(version) {
                        return None;
                    }
                    let obj = store.slot_value(*slot)?.as_object()?;
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || obj.is_symbol_primitive()
                    {
                        return None;
                    }
                    Some(obj.address())
                })
            })
        {
            #[cfg(debug_assertions)]
            if policy.verify {
                let generic = self.own_property("prototype").expect("guarded own data");
                assert!(
                    !generic.is_accessor()
                        && generic
                            .value
                            .as_object()
                            .is_some_and(|o| o.address() == addr)
                );
            }
            crate::diagnostics::count!(property_constructor_prototype_hits);
            return Some(addr);
        }
        let val = self.constructor_prototype_data_slow(policy.enabled)?;
        let obj = val.as_object()?;
        if obj.is_module_namespace_exotic()
            || obj.is_typed_array_exotic()
            || obj.is_symbol_primitive()
        {
            return None;
        }
        Some(obj.address())
    }
    #[cold]
    #[inline(never)]
    fn constructor_prototype_data_slow(&self, enabled: bool) -> Option<Value> {
        crate::diagnostics::count!(property_constructor_prototype_misses);
        let property = self.own_property("prototype")?;
        if property.is_accessor() {
            return None;
        }
        if enabled {
            let link = self.with_named(|store| {
                let store = store?;
                let key = store.domain().find("prototype")?;
                Some((store.version(), store.data_slot(&key).ok()??))
            });
            self.auxiliary
                .with_cold_mut(|cold| cold.constructor_prototype_slot = link);
        }
        Some(property.value)
    }
    fn linked_instance_receiver(
        &self,
        domain: &crate::property::atom::AtomDomain,
        allow_function: bool,
    ) -> Option<ObjectRef> {
        let policy = self.property_domain().ic_policy();
        if policy.enabled
            && let Some(receiver) = self.auxiliary.with_cold_mut(|cold| {
                let (version, slot) = cold.constructor_prototype_slot.as_ref()?;
                let value = self.with_named(|store| {
                    let store = store?;
                    store
                        .matches_version(version)
                        .then(|| store.load_guarded_data(*slot))
                        .flatten()
                })?;
                #[cfg(debug_assertions)]
                if policy.verify {
                    let generic = self
                        .own_property("prototype")
                        .expect("guarded own prototype");
                    assert!(!generic.is_accessor() && generic.value.same_value(&value));
                }
                let prototype = admitted_prototype(value, allow_function)?;
                crate::diagnostics::count!(property_constructor_prototype_hits);
                Some(ObjectRef::with_constructor_layout(
                    &mut cold.receiver_layout,
                    domain,
                    Some(prototype),
                ))
            })
        {
            return Some(receiver);
        }
        crate::diagnostics::count!(property_constructor_prototype_misses);
        // Lazy materialization/accessor decisions happen outside the cold borrow.
        let property = self.own_property("prototype")?;
        if property.is_accessor() {
            return None;
        }
        let prototype = admitted_prototype(property.value, allow_function)?;
        let slot = if policy.enabled {
            self.with_named(|store| {
                let store = store?;
                let key = store.domain().find("prototype")?;
                Some((store.version(), store.data_slot(&key).ok()??))
            })
        } else {
            None
        };
        self.auxiliary.with_cold_mut(|cold| {
            cold.constructor_prototype_slot = slot;
            Some(ObjectRef::with_constructor_layout(
                &mut cold.receiver_layout,
                domain,
                Some(prototype),
            ))
        })
    }
}
fn admitted_prototype(value: Value, allow_function: bool) -> Option<Prototype> {
    match value.into_owned() {
        crate::ValueOwned::Object(object) if !object.is_symbol_primitive() => {
            Some(Prototype::Object(object))
        }
        crate::ValueOwned::Function(function) if allow_function => {
            Some(Prototype::Function(function))
        }
        _ => None,
    }
}
