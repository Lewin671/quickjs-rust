//! Property reads, deletion and key enumeration for the interpreter, the
//! global-store paths, and the number fast paths other tiers share.
//!
//! `get_property` is the full `[[Get]]`. The `try_direct_get*` and
//! `try_cached_get_string` readers answer only when the result is a data
//! value found without running user code; otherwise they return `None` and
//! the caller takes the full path. A fast path here is never the only
//! implementation of a behaviour.

use crate::{
    JsString, NativeFunction, ObjectRef, Property, PropertyKey, Value, array_prototype,
    function_own_js_property_descriptor, string, symbol,
};

use crate::bytecode::ir::NamedPropertyCache;
use crate::bytecode::vm::Vm;

mod chain;
mod enumerate;
mod numeric;
mod write;

use chain::prototype_chain_property;
pub(in crate::bytecode) use chain::{
    DirectPropertyRead, ProxyInChain, delete_property_key, get_property, get_property_key,
    ordinary_chain_accessor, ordinary_chain_data_value, ordinary_chain_property,
    ordinary_chain_symbol_property, prototype_chain_has_index_hazard,
    prototype_chain_has_typed_array, prototype_chain_needs_recursive_set,
};
pub(in crate::bytecode) use enumerate::{enumerable_keys, enumerable_keys_ordinary_fast};
pub(crate) use numeric::fast_number_binary_numbers;
pub(in crate::bytecode) use numeric::{
    array_index_from_number, eval_number_binary_code_into, eval_number_binary_code_into_pinned,
    eval_number_unary_into, fast_number_binary, fast_number_unary,
};

impl Vm<'_, '_> {
    /// Whether an indexed property or exotic object anywhere above an ordinary
    /// array could intercept `array[index] = value`.
    ///
    /// The standard realm chain is always
    /// `Array.prototype -> Object.prototype -> null`. Keep that overwhelmingly
    /// common case O(1): both intrinsic identities are cached by the VM, and the
    /// guard reads only two prototype slots plus the two maintained own-index
    /// counters. If user code changes either prototype link, walk the custom
    /// chain instead. Any Proxy, function, or integer-indexed exotic object is
    /// conservatively hazardous because its `[[Set]]` cannot be reduced to an
    /// ordinary own-index count.
    ///
    /// Rebinding the mutable `Array` or `Object` global does not change these
    /// stable realm intrinsics.
    pub(in crate::bytecode) fn array_prototype_chain_has_index_hazard(&mut self) -> Option<bool> {
        if let (Some(array_prototype), Some(object_prototype)) = (
            self.realm().array_prototype_ref(),
            self.realm().object_prototype_ref(),
        ) {
            if matches!(
                array_prototype.prototype_slot(),
                Some(crate::Prototype::Object(ref prototype))
                    if prototype.ptr_eq(object_prototype)
            ) && object_prototype.prototype_slot().is_none()
            {
                return Some(
                    array_prototype.has_own_index_property()
                        || object_prototype.has_own_index_property(),
                );
            }
            return Some(prototype_chain_has_index_hazard(Some(
                crate::Prototype::Object(array_prototype.clone()),
            )));
        }

        let array_prototype = array_prototype(&self.context())?;
        let object_prototype = crate::object_prototype(&self.context())?;
        if matches!(
            array_prototype.prototype_slot(),
            Some(crate::Prototype::Object(ref prototype))
                if prototype.ptr_eq(&object_prototype)
        ) && object_prototype.prototype_slot().is_none()
        {
            return Some(
                array_prototype.has_own_index_property()
                    || object_prototype.has_own_index_property(),
            );
        }

        Some(prototype_chain_has_index_hazard(Some(
            crate::Prototype::Object(array_prototype),
        )))
    }

    /// Whether an array uses this realm's ordinary Array.prototype, either via
    /// the implicit literal-array slot or the explicit slot installed by the
    /// intrinsic `new Array(...)` constructor.
    pub(in crate::bytecode) fn array_uses_realm_prototype(
        &mut self,
        array: &crate::ArrayRef,
    ) -> bool {
        if let Some(prototype) = self.realm().array_prototype_ref() {
            return array.uses_prototype_object(prototype);
        }
        array_prototype(&self.context())
            .is_some_and(|prototype| array.uses_prototype_object(&prototype))
    }

    /// Returns the realm's intrinsic Object.prototype in O(1) from the realm's
    /// OnceCell, falling back to context resolution only in bare unit-test realms.
    pub(in crate::bytecode) fn cached_object_prototype(&mut self) -> Option<ObjectRef> {
        self.realm()
            .object_prototype_ref()
            .cloned()
            .or_else(|| crate::object_prototype(&self.context()))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn is_global_object(&self, value: &Value) -> bool {
        let Some(object) = value.as_object() else {
            return false;
        };
        self.realm().is_global_object(object)
    }

    /// Resolves a property get through the prototype chain without cloning the
    /// realm env, returning `Some(value)` only when the descriptor is a plain
    /// data property (no getter). Returns `None` to signal that the generic
    /// clone-and-writeback path is required: any accessor descriptor, a Proxy
    /// target, or a primitive base that needs intrinsic lookups not covered
    /// here. Prototype intrinsics normally use a realm-only environment,
    /// avoiding the full `current_env()` frame materialization on the dominant
    /// method-call and member-read patterns. The marked-realm compatibility
    /// path retains the complete frame view. Ordinary frame bindings named
    /// `String`, `Number`, and so on cannot affect a primitive value's
    /// intrinsic prototype.
    pub(in crate::bytecode) fn try_direct_get(
        &mut self,
        object: &Value,
        key: &PropertyKey,
    ) -> Option<Value> {
        match key {
            PropertyKey::Index(idx) => {
                let index = *idx as usize;
                match object.view() {
                    crate::ValueView::Array(elements) => {
                        if let Some(value) = elements.direct_dense_index_fast(index) {
                            return Some(value);
                        }
                        if let Some(value) = elements.direct_dense_index_value(index) {
                            return Some(value);
                        }
                        if elements.has_property_at_index(index) {
                            return None;
                        }
                        let env = self.context();
                        if !elements.prototype_chain_intercepts_index_write(&env) {
                            return Some(Value::undefined());
                        }
                        None
                    }
                    crate::ValueView::Object(obj)
                        if crate::typed_array::is_typed_array_object(obj) =>
                    {
                        Some(crate::typed_array::integer_indexed_value(obj, index))
                    }
                    crate::ValueView::String(text) => text
                        .unit_at(index)
                        .map(|unit| Value::string(JsString::from_code_unit(unit))),
                    _ => None,
                }
            }
            PropertyKey::String(name) => self.try_direct_get_string(object, name),
            PropertyKey::Symbol(symbol) => self.try_direct_get_symbol(object, symbol),
        }
    }

    pub(in crate::bytecode) fn try_direct_get_string(
        &mut self,
        object: &Value,
        key: &JsString,
    ) -> Option<Value> {
        match object.view() {
            crate::ValueView::Object(object) => {
                if symbol::is_symbol_primitive(object) {
                    if let Some(prototype) = self
                        .realm()
                        .primitive_prototype(crate::context::PrimitiveIntrinsic::Symbol)
                    {
                        return match ordinary_chain_data_value(&prototype, key) {
                            Ok(DirectPropertyRead::Data(value)) => Some(value),
                            Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                            Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                        };
                    }
                    return None;
                }
                if crate::typed_array::is_typed_array_object(object) {
                    if let Some(ascii) = key.as_ascii() {
                        match crate::typed_array::indexed_element_value(object, ascii) {
                            crate::typed_array::IndexedRead::Present(value) => return Some(*value),
                            crate::typed_array::IndexedRead::Missing => {
                                return Some(Value::undefined());
                            }
                            crate::typed_array::IndexedRead::NotIndexed => {}
                        }
                        if ascii == "length" && typed_array_default_length_accessor(object) {
                            return Some(Value::number(
                                crate::typed_array::typed_array_length(object) as f64,
                            ));
                        }
                    }
                }
                if object.is_module_namespace_exotic() {
                    return None;
                }
                match ordinary_chain_data_value(object, key) {
                    Err(ProxyInChain) => None,
                    Ok(DirectPropertyRead::Data(value)) => Some(value),
                    Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                    Ok(DirectPropertyRead::NeedsSlowPath) => key.as_ascii().and_then(|ascii| {
                        crate::regexp::default_regexp_source_accessor_value(
                            object,
                            ascii,
                            &self.context(),
                        )
                    }),
                }
            }
            crate::ValueView::Map(map) => match ordinary_chain_data_value(&map.object(), key) {
                Err(ProxyInChain) => None,
                Ok(DirectPropertyRead::Data(value)) => Some(value),
                Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                Ok(DirectPropertyRead::NeedsSlowPath) => None,
            },
            crate::ValueView::Set(set) => match ordinary_chain_data_value(&set.object(), key) {
                Err(ProxyInChain) => None,
                Ok(DirectPropertyRead::Data(value)) => Some(value),
                Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                Ok(DirectPropertyRead::NeedsSlowPath) => None,
            },
            crate::ValueView::Array(elements) => {
                if key.eq_str("length") {
                    return Some(Value::number(elements.len() as f64));
                }
                // Mirror the order in `property_value_key`: a present dense
                // element wins, then an own (possibly accessor) descriptor, then
                // the prototype chain. `data_property_value` bails on accessors.
                let descriptor = key
                    .as_ascii()
                    .and_then(crate::array_index_property_key)
                    .and_then(|index| elements.get(index).map(Property::enumerable))
                    .or_else(|| elements.property_js(key));
                if descriptor.is_some() {
                    return data_property_value(descriptor);
                }
                match elements.effective_prototype_slot(&self.context()) {
                    Some(crate::Prototype::Object(prototype)) => {
                        match ordinary_chain_data_value(&prototype, key) {
                            Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                            Ok(DirectPropertyRead::Data(value)) => Some(value),
                            Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        }
                    }
                    Some(
                        crate::Prototype::Array(_)
                        | crate::Prototype::Function(_)
                        | crate::Prototype::Proxy(_),
                    ) => None,
                    None => Some(Value::undefined()),

                    Some(crate::Prototype::Map(_carrier)) => {
                        let prototype = _carrier.object();

                        match ordinary_chain_data_value(&prototype, key) {
                            Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                            Ok(DirectPropertyRead::Data(value)) => Some(value),
                            Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        }
                    }

                    Some(crate::Prototype::Set(_carrier)) => {
                        let prototype = _carrier.object();

                        match ordinary_chain_data_value(&prototype, key) {
                            Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                            Ok(DirectPropertyRead::Data(value)) => Some(value),
                            Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        }
                    }
                }
            }
            crate::ValueView::Function(function) => {
                let descriptor =
                    if let Some(property) = function_own_js_property_descriptor(function, key) {
                        Ok(Some(property))
                    } else {
                        let env = self.context();
                        let prototype = match function.internal_prototype_slot() {
                            Some(prototype) => prototype,
                            None => crate::function_intrinsic_prototype_slot(&env),
                        };
                        prototype_chain_property(prototype, key, Some(&env))
                    };
                match descriptor {
                    Err(ProxyInChain) => None,
                    Ok(Some(property)) => data_property_value(Some(property)),
                    // A function with no native-error parent (the only remaining
                    // generic branch) resolves to undefined; bail when a parent
                    // could contribute so the slow path stays authoritative.
                    Ok(None) if function.native.is_none() => Some(Value::undefined()),
                    Ok(None) => None,
                }
            }
            crate::ValueView::String(value) => {
                if key.eq_str("length") {
                    return Some(Value::number(value.len_units() as f64));
                }
                if let Some(ascii) = key.as_ascii()
                    && let Some(value) = string::string_property(value, ascii)
                {
                    return Some(value);
                }
                // Ordinary realms own a stable `%String.prototype%` slot. Walk
                // that live object directly so primitive method reads do not
                // rebuild a crate::context::ActivationContext and rediscover the mutable String binding
                // on every iteration. Accessors, Proxies, and exotic links
                // decline before observable work and replay the generic path.
                if let Some(prototype) = self.realm().string_prototype_ref() {
                    return match ordinary_chain_data_value(prototype, key) {
                        Ok(DirectPropertyRead::Data(value)) => Some(value),
                        Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                    };
                }
                None
            }
            crate::ValueView::Number(_) => {
                if let Some(prototype) = self
                    .realm()
                    .primitive_prototype(crate::context::PrimitiveIntrinsic::Number)
                {
                    return match ordinary_chain_data_value(&prototype, key) {
                        Ok(DirectPropertyRead::Data(value)) => Some(value),
                        Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                    };
                }
                None
            }
            crate::ValueView::Boolean(_) => {
                if let Some(prototype) = self
                    .realm()
                    .primitive_prototype(crate::context::PrimitiveIntrinsic::Boolean)
                {
                    return match ordinary_chain_data_value(&prototype, key) {
                        Ok(DirectPropertyRead::Data(value)) => Some(value),
                        Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                    };
                }
                None
            }
            crate::ValueView::BigInt(_) => {
                if let Some(prototype) = self
                    .realm()
                    .primitive_prototype(crate::context::PrimitiveIntrinsic::BigInt)
                {
                    return match ordinary_chain_data_value(&prototype, key) {
                        Ok(DirectPropertyRead::Data(value)) => Some(value),
                        Ok(DirectPropertyRead::Missing) => Some(Value::undefined()),
                        Err(ProxyInChain) | Ok(DirectPropertyRead::NeedsSlowPath) => None,
                    };
                }
                None
            }
            // Proxy needs trap dispatch; Null/Undefined raise catchable errors.
            crate::ValueView::Proxy(_) | crate::ValueView::Null | crate::ValueView::Undefined => {
                None
            }
        }
    }

    /// Phase-1 TypedArray `.length` IC fast path writing directly into `dst`:
    /// verifies the cached `%TypedArray%.prototype.length` native getter without
    /// cloning `Property` / upgrading `Weak`s on warm mono or poly hits, warms
    /// the cache on first access, serves shadowed own data properties, and
    /// declines custom JS getters to Phase 2.
    #[inline(never)]
    pub(in crate::bytecode) fn cached_typed_array_length_into(
        domain: &crate::property::atom::AtomDomain,
        value: &Value,
        object: &ObjectRef,
        cache: &NamedPropertyCache,
        dst: &mut Value,
    ) -> bool {
        if cache.has_cached_native_getter(value, NativeFunction::TypedArrayPrototypeLength) {
            crate::bytecode::frame_bank::store_number_slot(
                dst,
                crate::typed_array::typed_array_length(object) as f64,
            );
            return true;
        }
        if let Some(property) = cache.accessor(value) {
            if matches!(
                property.getter().as_ref().map(|v| v.view()),
                Some(crate::ValueView::Function(getter))
                    if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
            ) {
                crate::bytecode::frame_bank::store_number_slot(
                    dst,
                    crate::typed_array::typed_array_length(object) as f64,
                );
                return true;
            }
            return false;
        }
        use crate::bytecode::named_property_cache::ReadOutcome;
        match cache.read_outcome_in_domain(value, "length", Some(domain)) {
            Some(ReadOutcome::Value(v)) => {
                crate::bytecode::frame_bank::store_slot(dst, v);
                true
            }
            Some(ReadOutcome::Accessor(property))
                if matches!(
                    property.getter().as_ref().map(|v| v.view()),
                    Some(crate::ValueView::Function(getter))
                        if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
                ) =>
            {
                crate::bytecode::frame_bank::store_number_slot(
                    dst,
                    crate::typed_array::typed_array_length(object) as f64,
                );
                true
            }
            _ => false,
        }
    }

    /// The IC proves the current accessor before this side-effect-free builtin
    /// shortcut; custom accessors still execute through the ordinary call path.
    #[inline(never)]
    pub(in crate::bytecode) fn cached_typed_array_length(
        value: &Value,
        object: &ObjectRef,
        cache: &NamedPropertyCache,
    ) -> Option<Value> {
        if cache.has_cached_native_getter(value, NativeFunction::TypedArrayPrototypeLength) {
            return Some(Value::number(
                crate::typed_array::typed_array_length(object) as f64,
            ));
        }
        if let Some(property) = cache.accessor(value) {
            return matches!(
                property.getter().as_ref().map(|v| v.view()),
                Some(crate::ValueView::Function(getter))
                    if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
            )
            .then(|| Value::number(crate::typed_array::typed_array_length(object) as f64));
        }
        use crate::bytecode::named_property_cache::ReadOutcome;
        match cache.read_outcome(value, "length")? {
            ReadOutcome::Value(value) => Some(value),
            ReadOutcome::Accessor(property)
                if matches!(
                    property.getter().as_ref().map(|v| v.view()),
                    Some(crate::ValueView::Function(getter))
                        if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
                ) =>
            {
                Some(Value::number(
                    crate::typed_array::typed_array_length(object) as f64,
                ))
            }
            ReadOutcome::Accessor(_) => None,
        }
    }
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn cached_get_named_miss_outcome(
        &mut self,
        object: &Value,
        name: &crate::property::atom::Atom,
        cache: &NamedPropertyCache,
    ) -> Option<crate::bytecode::named_property_cache::ReadOutcome> {
        use crate::bytecode::named_property_cache::ReadOutcome;
        if object.as_js_string().is_some()
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) =
                cache.read_or_record_string_prototype(proto, name, Some(self.realm().atoms()))
        {
            return Some(ReadOutcome::Value(value));
        }
        cache
            .read_outcome_after_data_miss(object, name, Some(self.realm().atoms()))
            .or_else(|| {
                self.try_direct_get_string(object, name.js_string())
                    .map(ReadOutcome::Value)
            })
    }

    fn try_direct_get_symbol(&mut self, object: &Value, symbol: &ObjectRef) -> Option<Value> {
        match object.view() {
            crate::ValueView::Object(object) if !symbol::is_symbol_primitive(object) => {
                match ordinary_chain_symbol_property(object, symbol) {
                    Err(ProxyInChain) => None,
                    Ok(property) => data_property_value(property),
                }
            }
            crate::ValueView::Map(map) => {
                match ordinary_chain_symbol_property(&map.object(), symbol) {
                    Err(ProxyInChain) => None,
                    Ok(property) => data_property_value(property),
                }
            }
            crate::ValueView::Set(set) => {
                match ordinary_chain_symbol_property(&set.object(), symbol) {
                    Err(ProxyInChain) => None,
                    Ok(property) => data_property_value(property),
                }
            }
            crate::ValueView::Array(elements) => {
                if let Some(property) = elements.symbol_property(symbol) {
                    return data_property_value(Some(property));
                }
                match elements.effective_prototype_slot(&self.context()) {
                    Some(crate::Prototype::Object(prototype)) => {
                        match ordinary_chain_symbol_property(&prototype, symbol) {
                            Err(ProxyInChain) => None,
                            Ok(property) => data_property_value(property),
                        }
                    }
                    Some(
                        crate::Prototype::Array(_)
                        | crate::Prototype::Function(_)
                        | crate::Prototype::Proxy(_),
                    ) => None,
                    None => Some(Value::undefined()),

                    Some(crate::Prototype::Map(_carrier)) => {
                        let prototype = _carrier.object();

                        match ordinary_chain_symbol_property(&prototype, symbol) {
                            Err(ProxyInChain) => None,
                            Ok(property) => data_property_value(property),
                        }
                    }

                    Some(crate::Prototype::Set(_carrier)) => {
                        let prototype = _carrier.object();

                        match ordinary_chain_symbol_property(&prototype, symbol) {
                            Err(ProxyInChain) => None,
                            Ok(property) => data_property_value(property),
                        }
                    }
                }
            }
            // Function symbol lookup and the primitive wrappers go through the
            // slow path so their intrinsic resolution stays in one place.
            _ => None,
        }
    }
}

/// Extracts a plain data value from a resolved descriptor. Returns `None` for
/// an accessor (a getter must run, which the slow path handles) so the caller
/// falls back to the clone-and-writeback get path.
fn data_property_value(property: Option<Property>) -> Option<Value> {
    match property {
        None => Some(Value::undefined()),
        Some(property) if property.is_accessor() => None,
        Some(property) => Some(property.value),
    }
}

fn typed_array_default_length_accessor(object: &ObjectRef) -> bool {
    let length_key = JsString::from("length");
    let Ok(Some(property)) = ordinary_chain_property(object, &length_key) else {
        return false;
    };
    matches!(
        property.getter().as_ref().map(|v| v.view()),
        Some(crate::ValueView::Function(getter))
            if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
    )
}

#[cold]
#[inline(never)]
pub(in crate::bytecode) fn fast_get_named_blocked_object_into(
    realm: &crate::context::Realm,
    bytecode: &crate::bytecode::ir::Bytecode,
    object: &Value,
    site: &crate::bytecode::reg_code::NamedGetSite,
    dst: &mut Value,
) -> bool {
    if let Some(receiver) = object.as_object()
        && receiver.is_typed_array_exotic()
        && !receiver.is_global_promoted()
    {
        let domain = realm.atoms();
        if site.is_length {
            Vm::cached_typed_array_length_into(domain, object, receiver, &site.cache, dst)
        } else if site.is_non_canonical_numeric {
            site.cache
                .get_slow_into(domain, Some(bytecode), Some(site.name), receiver, dst)
        } else {
            false
        }
    } else {
        false
    }
}
