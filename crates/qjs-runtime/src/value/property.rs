use std::rc::Rc;

use super::Value;

#[derive(Clone, Debug)]
pub(crate) struct AccessorState {
    get: Option<Value>,
    set: Option<Value>,
}

/// One of the two functions of an accessor property.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AccessorHalf {
    Get,
    Set,
}

impl AccessorState {
    #[inline(always)]
    pub(in crate::value) fn half(&self, half: AccessorHalf) -> Option<crate::Function> {
        let function = match half {
            AccessorHalf::Get => &self.get,
            AccessorHalf::Set => &self.set,
        };
        function.as_ref()?.as_function().cloned()
    }

    pub(in crate::value) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for value in [&mut self.get, &mut self.set].into_iter().flatten() {
            super::teardown::defer_if_last(value, pending);
        }
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(get) = &self.get {
            visitor.visit_value(get);
        }
        if let Some(set) = &self.set {
            visitor.visit_value(set);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Property {
    pub(crate) value: Value,
    // Property lookup clones descriptors frequently, so share the cold state
    // and copy it only when a descriptor mutation changes an accessor half.
    accessors: Option<Rc<AccessorState>>,
    pub(crate) enumerable: bool,
    pub(crate) writable: bool,
    pub(crate) configurable: bool,
}

/// A constant IC observes the existing accessor pair without owning its closures.
#[derive(Clone, Debug)]
pub(crate) struct WeakAccessorState(std::rc::Weak<AccessorState>);
impl WeakAccessorState {
    #[inline(always)]
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }

    /// The function of one half, if the pair is alive and has it.
    #[inline(always)]
    pub(crate) fn half(&self, half: AccessorHalf) -> Option<crate::Function> {
        self.0.upgrade()?.half(half)
    }

    pub(crate) fn upgrade(&self, enumerable: bool, configurable: bool) -> Option<Property> {
        Some(Property::from_shared_accessors(
            self.0.upgrade()?,
            enumerable,
            configurable,
        ))
    }
}

impl Property {
    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        super::teardown::defer_if_last(&mut self.value, pending);
        if let Some(acc) = self.accessors.take()
            && let Some(mut acc) = Rc::into_inner(acc)
        {
            acc.defer_children(pending);
        }
    }

    pub(crate) fn weak_accessors(&self) -> Option<WeakAccessorState> {
        self.accessors
            .as_ref()
            .map(|pair| WeakAccessorState(Rc::downgrade(pair)))
    }
    pub(in crate::value) fn shared_accessors(&self) -> Option<Rc<AccessorState>> {
        self.accessors.clone()
    }
    pub(crate) fn shared_accessors_ref(&self) -> Option<&Rc<AccessorState>> {
        self.accessors.as_ref()
    }
    pub(in crate::value) fn from_shared_accessors(
        accessors: Rc<AccessorState>,
        enumerable: bool,
        configurable: bool,
    ) -> Self {
        Self {
            value: Value::undefined(),
            accessors: Some(accessors),
            enumerable,
            writable: false,
            configurable,
        }
    }

    pub(crate) fn data(value: Value, enumerable: bool, writable: bool, configurable: bool) -> Self {
        Self {
            value,
            accessors: None,
            enumerable,
            writable,
            configurable,
        }
    }

    pub(crate) fn accessor(
        get: Option<Value>,
        set: Option<Value>,
        enumerable: bool,
        configurable: bool,
    ) -> Self {
        Self {
            value: Value::undefined(),
            accessors: Some(Rc::new(AccessorState { get, set })),
            enumerable,
            writable: false,
            configurable,
        }
    }

    pub(crate) fn enumerable(value: Value) -> Self {
        Self {
            value,
            accessors: None,
            enumerable: true,
            writable: true,
            configurable: true,
        }
    }

    pub(crate) fn non_enumerable(value: Value) -> Self {
        Self {
            value,
            accessors: None,
            enumerable: false,
            writable: true,
            configurable: true,
        }
    }

    pub(crate) fn fixed_non_enumerable(value: Value) -> Self {
        Self::data(value, false, false, false)
    }

    pub(crate) fn is_accessor(&self) -> bool {
        self.accessors.is_some()
    }

    /// The function of one half of an accessor property, if it has it.
    pub(crate) fn accessor_half(&self, half: AccessorHalf) -> Option<crate::Function> {
        self.accessors.as_deref()?.half(half)
    }

    pub(crate) fn getter(&self) -> Option<&Value> {
        self.accessors
            .as_deref()
            .and_then(|accessor| accessor.get.as_ref())
    }

    pub(crate) fn setter(&self) -> Option<&Value> {
        self.accessors
            .as_deref()
            .and_then(|accessor| accessor.set.as_ref())
    }

    #[cfg(test)]
    fn accessor_parts(&self) -> Option<(Option<&Value>, Option<&Value>)> {
        self.accessors
            .as_deref()
            .map(|accessor| (accessor.get.as_ref(), accessor.set.as_ref()))
    }

    pub(crate) fn into_accessor_parts(self) -> Option<(Option<Value>, Option<Value>)> {
        self.accessors
            .map(|accessors| match Rc::try_unwrap(accessors) {
                Ok(accessors) => (accessors.get, accessors.set),
                Err(accessors) => (accessors.get.clone(), accessors.set.clone()),
            })
    }

    pub(crate) fn merge_missing_accessor_halves(&mut self, existing: Self) {
        let (existing_get, existing_set) = existing
            .into_accessor_parts()
            .expect("only accessor properties can provide accessor halves");
        let accessors = Rc::make_mut(
            self.accessors
                .as_mut()
                .expect("only accessor properties can merge accessor halves"),
        );
        if accessors.get.is_none() {
            accessors.get = existing_get;
        }
        if accessors.set.is_none() {
            accessors.set = existing_set;
        }
    }

    pub(crate) fn set_getter(&mut self, get: Option<Value>) {
        Rc::make_mut(
            self.accessors
                .as_mut()
                .expect("only accessor properties have a getter slot"),
        )
        .get = get;
    }

    pub(crate) fn set_setter(&mut self, set: Option<Value>) {
        Rc::make_mut(
            self.accessors
                .as_mut()
                .expect("only accessor properties have a setter slot"),
        )
        .set = set;
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::Property;
    use crate::Value;

    #[test]
    fn weak_accessor_upgrade_reuses_the_pair_without_pinning_it() {
        let property = Property::accessor(Some(Value::undefined()), None, true, true);
        let weak = property.weak_accessors().unwrap();
        let hit = weak.upgrade(true, true).unwrap();
        assert!(Rc::ptr_eq(
            property.accessors.as_ref().unwrap(),
            hit.accessors.as_ref().unwrap()
        ));
        drop(hit);
        drop(property);
        assert!(weak.upgrade(true, true).is_none());
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn property_stays_within_four_machine_words() {
        #[cfg(not(feature = "portable-value"))]
        assert_eq!(std::mem::size_of::<Property>(), 24);
        #[cfg(feature = "portable-value")]
        assert_eq!(std::mem::size_of::<Property>(), 32);
    }

    #[test]
    fn data_property_keeps_accessor_storage_cold() {
        let property = Property::data(Value::number(3.0), true, true, false);

        assert!(!property.is_accessor());
        assert!(property.accessors.is_none());
        assert_eq!(property.value, Value::number(3.0));
        assert_eq!(property.accessor_parts(), None);
    }

    #[test]
    fn accessor_property_preserves_both_halves_and_data_invariants() {
        let getter = Value::number(1.0);
        let setter = Value::number(2.0);
        let mut property = Property::accessor(Some(getter.clone()), None, true, true);

        assert!(property.is_accessor());
        assert_eq!(property.value, Value::undefined());
        assert!(!property.writable);
        assert_eq!(property.getter(), Some(&getter));
        assert_eq!(property.setter(), None);

        property.set_setter(Some(setter.clone()));
        assert_eq!(
            property.accessor_parts(),
            Some((Some(&getter), Some(&setter)))
        );
    }

    #[test]
    fn empty_accessor_remains_distinct_from_a_data_property() {
        let property = Property::accessor(None, None, false, false);

        assert!(property.is_accessor());
        assert_eq!(property.accessor_parts(), Some((None, None)));
        assert_eq!(property.value, Value::undefined());
        assert!(!property.writable);
    }

    #[test]
    fn accessor_merge_only_fills_missing_halves() {
        let kept_getter = Value::number(1.0);
        let inherited_getter = Value::number(2.0);
        let inherited_setter = Value::number(3.0);
        let mut property = Property::accessor(Some(kept_getter.clone()), None, true, true);

        property.merge_missing_accessor_halves(Property::accessor(
            Some(inherited_getter),
            Some(inherited_setter.clone()),
            true,
            true,
        ));

        assert_eq!(
            property.accessor_parts(),
            Some((Some(&kept_getter), Some(&inherited_setter)))
        );
    }

    #[test]
    fn accessor_clone_shares_cold_state_until_mutation() {
        let getter = Value::number(1.0);
        let setter = Value::number(2.0);
        let mut property = Property::accessor(Some(getter.clone()), None, true, true);
        let cloned = property.clone();

        assert!(Rc::ptr_eq(
            property.accessors.as_ref().unwrap(),
            cloned.accessors.as_ref().unwrap()
        ));

        property.set_setter(Some(setter.clone()));

        assert!(!Rc::ptr_eq(
            property.accessors.as_ref().unwrap(),
            cloned.accessors.as_ref().unwrap()
        ));
        assert_eq!(
            property.accessor_parts(),
            Some((Some(&getter), Some(&setter)))
        );
        assert_eq!(cloned.accessor_parts(), Some((Some(&getter), None)));
    }
}
