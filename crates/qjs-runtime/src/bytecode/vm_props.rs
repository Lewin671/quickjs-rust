//! Property reads, deletion and key enumeration for the interpreter, the
//! global-store paths, and the number fast paths other tiers share.
//!
//! `get_property` is the full `[[Get]]`. The `try_direct_get*` and
//! `try_cached_get_string` readers answer only when the result is a data
//! value found without running user code; otherwise they return `None` and
//! the caller takes the full path. A fast path here is never the only
//! implementation of a behaviour.

use qjs_ast::{BinaryOp, UnaryOp};

use crate::value::{OwnDataPropertyRead, OwnDataPropertyWrite};
use crate::{
    JsString, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    array_prototype, function_delete_own_js_property, function_delete_own_symbol_property,
    function_own_js_property_descriptor, function_own_property_names,
    inherited_primitive_prototype_js_descriptor, property_value_key,
    property_value_key_with_receiver, string, symbol,
};

use super::vm::Vm;

use super::ir::NamedPropertyCache;
use super::vm_set::property_set_uses_setter;

impl Vm<'_, '_> {
    /// Stores a statically named property, reusing the paired read cache only
    /// after it has proved an ordinary own data-property slot.
    pub(super) fn set_named_prop(
        &mut self,
        object: Value,
        value: Value,
        key_str: &str,
        key: &crate::property::atom::Atom,
        cache: Option<&NamedPropertyCache>,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        if !self.is_global_object(&object)
            && let Some(receiver) = object.as_ordinary_object()
        {
            let _ = key_str;
            if let Some(result) = cache
                .and_then(|cache| cache.write_in_domain(self.realm().atoms(), receiver, &value))
            {
                match result {
                    OwnDataPropertyWrite::Written => {
                        return Ok(value);
                    }
                    OwnDataPropertyWrite::ReadOnly => {
                        if is_strict {
                            return Err(RuntimeError {
                                thrown: None,
                                message: "TypeError: cannot set property".to_owned(),
                            });
                        }
                        return Ok(value);
                    }
                    OwnDataPropertyWrite::NeedsSlowPath => {}
                }
            }
            let before = cache.and_then(|cache| cache.before_write_version(receiver));
            let write = receiver.write_or_create_data_key(key, &value, false);
            match write.result {
                OwnDataPropertyWrite::Written => {
                    if let (Some(cache), Some(slot)) = (cache, write.cache_slot) {
                        cache.record_data_slot(
                            receiver,
                            key,
                            slot,
                            before,
                            write.created,
                            Some(self.realm().atoms()),
                        );
                    }
                    return Ok(value);
                }
                OwnDataPropertyWrite::ReadOnly => {
                    if is_strict {
                        return Err(RuntimeError {
                            thrown: None,
                            message: "TypeError: cannot set property".to_owned(),
                        });
                    }
                    return Ok(value);
                }
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
        }
        self.set_property_value(
            object,
            PropertyKey::String(key.js_string().clone()),
            value,
            is_strict,
        )
    }

    /// `store_global_binding`'s data-property write for a hoisted global
    /// var whose slot holds the realm's own cell for it: the global object's
    /// property is written by name and the cell through its handle, with no
    /// realm-table lookup while the table's generation is the one the slot
    /// was derived at, and one lookup of this name otherwise; either proves
    /// the cell is still the realm's for `name` (so no global lexical shares
    /// it). Never allocates the name. `None` leaves anything else to the
    /// by-name path.
    pub(super) fn try_store_realm_var_cell(
        &mut self,
        slot: usize,
        name: &str,
        value: &Value,
        is_strict: bool,
    ) -> Option<Result<(), RuntimeError>> {
        if !self.slot_is_realm_binding(slot) {
            return None;
        }
        let cell = self.local_upvalue_cell(slot)?.clone();
        if cell.metadata().kind != crate::binding::BindingKind::ObjectStorage
            || self.realm().binding_cells().generation() != self.active.realm_binding_generation
                && !self
                    .realm_binding_cell(name)
                    .is_some_and(|canonical| canonical.ptr_eq(&cell))
        {
            return None;
        }
        let Some(crate::ValueOwned::Object(global_this)) =
            self.realm().global_this().map(crate::Value::into_owned)
        else {
            return None;
        };
        match global_this.write_existing_own_data_property(name, value) {
            OwnDataPropertyWrite::Written => {
                cell.publish_object_value(value.clone());
                Some(Ok(()))
            }
            OwnDataPropertyWrite::ReadOnly if is_strict => Some(Err(RuntimeError {
                thrown: None,
                message: format!("TypeError: Cannot assign to read only property '{name}'"),
            })),
            OwnDataPropertyWrite::ReadOnly => Some(Ok(())),
            OwnDataPropertyWrite::NeedsSlowPath => None,
        }
    }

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
    pub(super) fn array_prototype_chain_has_index_hazard(&mut self) -> Option<bool> {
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
    pub(super) fn array_uses_realm_prototype(&mut self, array: &crate::ArrayRef) -> bool {
        if let Some(prototype) = self.realm().array_prototype_ref() {
            return array.uses_prototype_object(prototype);
        }
        array_prototype(&self.context())
            .is_some_and(|prototype| array.uses_prototype_object(&prototype))
    }

    /// Returns the realm's intrinsic Object.prototype in O(1) from the realm's
    /// OnceCell, falling back to context resolution only in bare unit-test realms.
    pub(super) fn cached_object_prototype(&mut self) -> Option<ObjectRef> {
        self.realm()
            .object_prototype_ref()
            .cloned()
            .or_else(|| crate::object_prototype(&self.context()))
    }

    pub(super) fn symbol_primitive_set_fails(
        &mut self,
        object: &Value,
        key: &crate::PropertyKey,
    ) -> bool {
        let Some(symbol_object) = object.as_object() else {
            return false;
        };
        if !symbol::is_symbol_primitive(symbol_object) {
            return false;
        }
        if matches!(key, crate::PropertyKey::String(_)) {
            return false;
        }
        let env = self.context();
        if property_set_uses_setter(object, key, &env) {
            return false;
        }
        // A Proxy anywhere in the prototype chain may carry a `set` trap that
        // `property_set_uses_setter` cannot inspect; the assignment must still
        // be attempted so the trap observes it. Only a plain data write onto the
        // Symbol primitive is the silent no-op (strict TypeError).
        !crate::constructor_named_prototype(&env, "Symbol").is_some_and(|prototype| {
            prototype_chain_has_proxy(Some(crate::Prototype::Object(prototype)))
        })
    }

    #[inline(always)]
    pub(super) fn is_global_object(&self, value: &Value) -> bool {
        let Some(object) = value.as_object() else {
            return false;
        };
        self.realm().is_global_object(object)
    }

    pub(super) fn delete_prop(
        &mut self,
        obj_reg: u16,
        key_reg: u16,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        let key_value = self.take_reg(key_reg);
        let object = self.take_reg(obj_reg);
        let key = self.coerce_property_key(key_value)?;
        let result = self.with_context(|env| delete_property_key(object, &key, env))?;
        if is_strict && matches!(result.view(), crate::ValueView::Boolean(false)) {
            return Err(RuntimeError {
                thrown: None,
                message: "cannot delete non-configurable property in strict mode".to_owned(),
            });
        }
        Ok(result)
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
    pub(super) fn try_direct_get(&mut self, object: &Value, key: &PropertyKey) -> Option<Value> {
        match key {
            PropertyKey::String(name) => self.try_direct_get_string(object, name),
            PropertyKey::Symbol(symbol) => self.try_direct_get_symbol(object, symbol),
        }
    }

    pub(super) fn try_direct_get_string(
        &mut self,
        object: &Value,
        key: &JsString,
    ) -> Option<Value> {
        match object.view() {
            crate::ValueView::Object(object) => {
                if symbol::is_symbol_primitive(object) {
                    let env = self.context();
                    return data_property_value(inherited_primitive_prototype_js_descriptor(
                        &env, "Symbol", key,
                    ));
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
                let env = self.context();
                data_property_value(inherited_primitive_prototype_js_descriptor(
                    &env, "String", key,
                ))
            }
            crate::ValueView::Number(_) => {
                let env = self.context();
                data_property_value(inherited_primitive_prototype_js_descriptor(
                    &env, "Number", key,
                ))
            }
            crate::ValueView::Boolean(_) => {
                let env = self.context();
                data_property_value(inherited_primitive_prototype_js_descriptor(
                    &env, "Boolean", key,
                ))
            }
            crate::ValueView::BigInt(_) => {
                let env = self.context();
                data_property_value(inherited_primitive_prototype_js_descriptor(
                    &env, "BigInt", key,
                ))
            }
            // Proxy needs trap dispatch; Null/Undefined raise catchable errors.
            crate::ValueView::Proxy(_) | crate::ValueView::Null | crate::ValueView::Undefined => {
                None
            }
        }
    }

    /// Invokes an ordinary object's getter without materializing the caller's
    /// compatibility environment when the getter already satisfies the direct
    /// leaf contract. Such a getter cannot observe direct eval, `with`, or a
    /// caller-local writeback channel; shared realm and upvalue state remains
    /// live through the function object. Accessors outside that contract and
    /// any exotic or Proxy-bearing chain retain the generic path.
    pub(super) fn try_direct_leaf_getter(
        &mut self,
        receiver: &Value,
        key: &JsString,
    ) -> Option<Result<Value, RuntimeError>> {
        self.with_context(|env| direct_leaf_getter(receiver, key, env))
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
            super::frame_bank::store_number_slot(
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
                super::frame_bank::store_number_slot(
                    dst,
                    crate::typed_array::typed_array_length(object) as f64,
                );
                return true;
            }
            return false;
        }
        use super::named_property_cache::ReadOutcome;
        match cache.read_outcome_in_domain(value, "length", Some(domain)) {
            Some(ReadOutcome::Value(v)) => {
                super::frame_bank::store_slot(dst, v);
                true
            }
            Some(ReadOutcome::Accessor(property))
                if matches!(
                    property.getter().as_ref().map(|v| v.view()),
                    Some(crate::ValueView::Function(getter))
                        if getter.native_kind() == Some(NativeFunction::TypedArrayPrototypeLength)
                ) =>
            {
                super::frame_bank::store_number_slot(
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
    pub(super) fn cached_typed_array_length(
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
        use super::named_property_cache::ReadOutcome;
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
    pub(super) fn cached_get_named_miss_outcome(
        &mut self,
        object: &Value,
        name: &crate::property::atom::Atom,
        cache: &NamedPropertyCache,
    ) -> Option<super::named_property_cache::ReadOutcome> {
        use super::named_property_cache::ReadOutcome;
        if object.as_js_string().is_some() {
            let key = name.js_string();
            if !key.eq_str("length")
                && key
                    .as_ascii()
                    .and_then(crate::string::canonical_string_index)
                    .is_none()
                && let Some(proto) = self.realm().string_prototype_ref()
                && cache.record_existing_data(proto, key, Some(self.realm().atoms()))
                && let Some(value) = cache.get(proto)
            {
                return Some(ReadOutcome::Value(value));
            }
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

    pub(super) fn store_global_strict(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, true)? {
            return self.assign_scope_binding(&reference, value, true);
        }
        if self.has_global_binding_root() {
            return self.store_global_binding(name, value, true);
        }
        if self.has_module_import(name) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        let slot = self
            .current_bytecode()
            .local_slot(name)
            .filter(|&slot| self.is_global_mirror_slot(slot));
        self.store_bound_global(slot, name, value, true)
    }

    /// The global store every interpreter path takes once no scope, module
    /// import or binding root intercepts `name`. A realm var slot whose cell
    /// provably still names an own writable data property of the global
    /// object (no global lexical can share the name) is written through that
    /// cell; anything else is the exact
    /// [`crate::binding::set_bound_global`]. Either way a frame copy of the
    /// binding in `slot` is then refreshed so later loads see the canonical
    /// binding.
    pub(super) fn store_bound_global(
        &mut self,
        slot: Option<usize>,
        name: &str,
        value: Value,
        strict: bool,
    ) -> Result<(), RuntimeError> {
        if let Some(slot) = slot
            && let Some(result) = self.try_store_realm_var_cell(slot, name, &value, strict)
        {
            self.clear_local_slot(slot);
            return result;
        }
        let result = self.store_global_binding(name, value, strict);
        if let Some(slot) = slot {
            self.refresh_global_slot_copy(slot, name);
        }
        result
    }

    /// Resolves the local slot by name before delegating. Used only by
    /// callers without a compile-time-known slot (indirect/dynamic paths);
    /// the compiled `Op::StoreGlobalSloppy { slot, .. }` dispatch already
    /// knows the slot and calls [`Self::store_global_sloppy_at_slot`]
    /// directly instead, skipping this name-table hash lookup.
    pub(super) fn store_global_sloppy(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        let slot = self.current_bytecode().local_slot(name);
        self.store_global_sloppy_with_slot(slot, name, value)
    }

    /// A hoisted global `var`'s slot is known at compile time (the emitting
    /// branch only fires when the name is already in the bytecode's hoisted
    /// set), so `Op::StoreGlobalSloppy { slot, name }` carries it directly —
    /// this skips the `bytecode.local_slot(name)` hash lookup that
    /// [`Self::store_global_sloppy`] still has to perform for callers without
    /// a pre-resolved slot.
    pub(super) fn store_global_sloppy_at_slot(
        &mut self,
        slot: usize,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        self.store_global_sloppy_with_slot(Some(slot), name, value)
    }

    fn store_global_sloppy_with_slot(
        &mut self,
        slot: Option<usize>,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, false)? {
            return self.assign_scope_binding(&reference, value, false);
        }
        if self.has_global_binding_root() {
            if let Some(slot) = slot
                && let Some(result) = self.try_store_realm_var_cell(slot, name, &value, false)
            {
                return result;
            }
            return self.store_global_binding(name, value, false);
        }
        if self.has_module_import(name) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        let slot = slot.filter(|&slot| self.is_global_mirror_slot(slot));
        self.store_bound_global(slot, name, value, false)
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

/// Signals that an inline [[Prototype]]-chain walk reached a node whose
/// internal methods or virtual descriptors must remain observable. The VM fast
/// paths defer Proxies and module namespaces to the generic path.
pub(super) struct ProxyInChain;

pub(super) enum DirectPropertyRead {
    Missing,
    Data(Value),
    NeedsSlowPath,
}

/// Walks an ordinary object's string-keyed prototype chain for the VM get fast
/// path. Ordinary data properties copy only their value from the HashMap;
/// accessors and other observable special cases signal a slow-path fallback.
pub(super) fn ordinary_chain_data_value(
    object: &ObjectRef,
    key: &JsString,
) -> Result<DirectPropertyRead, ProxyInChain> {
    if object.is_typed_array_exotic()
        && let Some(ascii_key) = key.as_ascii()
    {
        match crate::typed_array::indexed_element_value(object, ascii_key) {
            crate::typed_array::IndexedRead::Present(v) => {
                return Ok(DirectPropertyRead::Data(*v));
            }
            crate::typed_array::IndexedRead::Missing => return Ok(DirectPropertyRead::Missing),
            crate::typed_array::IndexedRead::NotIndexed => {}
        }
    }
    match object.own_data_property_read_string(key) {
        OwnDataPropertyRead::Data(value) => return Ok(DirectPropertyRead::Data(value)),
        OwnDataPropertyRead::NeedsSlowPath => return Ok(DirectPropertyRead::NeedsSlowPath),
        OwnDataPropertyRead::Missing => {}
    }
    let mut current = match object.prototype_slot() {
        Some(crate::Prototype::Object(next)) => next,
        Some(crate::Prototype::Map(carrier)) => carrier.object(),
        Some(crate::Prototype::Set(carrier)) => carrier.object(),
        Some(crate::Prototype::Array(_)) | Some(crate::Prototype::Function(_)) => {
            return Ok(DirectPropertyRead::NeedsSlowPath);
        }
        Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
        None => return Ok(DirectPropertyRead::Missing),
    };
    loop {
        if current.is_typed_array_exotic()
            && let Some(ascii_key) = key.as_ascii()
        {
            match crate::typed_array::indexed_element_value(&current, ascii_key) {
                crate::typed_array::IndexedRead::Present(v) => {
                    return Ok(DirectPropertyRead::Data(*v));
                }
                crate::typed_array::IndexedRead::Missing => return Ok(DirectPropertyRead::Missing),
                crate::typed_array::IndexedRead::NotIndexed => {}
            }
        }
        match current.own_data_property_read_string(key) {
            OwnDataPropertyRead::Data(value) => return Ok(DirectPropertyRead::Data(value)),
            OwnDataPropertyRead::NeedsSlowPath => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            OwnDataPropertyRead::Missing => {}
        }
        match current.prototype_slot() {
            Some(crate::Prototype::Object(next)) => current = next,
            Some(crate::Prototype::Array(_)) => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            Some(crate::Prototype::Function(_)) => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
            None => return Ok(DirectPropertyRead::Missing),

            Some(crate::Prototype::Map(_carrier)) => {
                let next = _carrier.object();
                current = next
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let next = _carrier.object();
                current = next
            }
        }
    }
}

/// `Vm::try_direct_leaf_getter` for an executor without a `Vm`: `env` is the
/// caller's environment and the host fields are the ones the caller's frame
/// would install.
pub(super) fn direct_leaf_getter(
    receiver: &Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let object = receiver.as_object()?;
    if symbol::is_symbol_primitive(object)
        || crate::typed_array::is_typed_array_object(object)
        || object.is_module_namespace_exotic()
    {
        return None;
    }
    let property = ordinary_chain_property(object, key).ok().flatten()?;
    let (getter, _) = property.into_accessor_parts()?;
    let getter = getter?;
    if !crate::function::is_direct_leaf_function(&getter) {
        return None;
    }
    if let Err(error) = env.check_call_entry() {
        return Some(Err(error));
    }
    Some(crate::function::call_direct_leaf_function(
        getter,
        receiver.clone(),
        &[],
        env,
    ))
}

/// Walks `object`'s own property then its [[Prototype]] chain for `key`,
/// matching `ObjectRef::property` for an all-ordinary chain. Returns
/// `Err(ProxyInChain)` when a Proxy is reached so the caller defers to the
/// proxy-aware slow path.
pub(super) fn ordinary_chain_property(
    object: &ObjectRef,
    key: &JsString,
) -> Result<Option<Property>, ProxyInChain> {
    prototype_chain_property(Some(crate::Prototype::Object(object.clone())), key, None)
}

/// Walks a first-class prototype chain without flattening observable exotic
/// nodes. `function_env` preserves the realm used to resolve implicit
/// `%Function.prototype%` links when a function is the original receiver.
fn prototype_chain_property(
    mut current: Option<crate::Prototype>,
    key: &JsString,
    function_env: Option<&crate::context::Context<'_>>,
) -> Result<Option<Property>, ProxyInChain> {
    let ascii = key.as_ascii();
    loop {
        match current {
            Some(crate::Prototype::Object(object)) => {
                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Array(array)) => {
                // A live array may later route through an exotic Proxy or
                // integer-indexed TypedArray. Function direct reads must keep
                // that entire node receiver-aware rather than flattening its
                // current descriptor chain.
                if function_env.is_some() {
                    return Err(ProxyInChain);
                }
                if let Some(property) = crate::array_own_js_property_descriptor(&array.array(), key)
                {
                    return Ok(Some(property));
                }
                current = array.effective_prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                if let Some(property) = function_own_js_property_descriptor(&function, key) {
                    return Ok(Some(property));
                }
                current = match function.internal_prototype_slot() {
                    Some(prototype) => prototype,
                    None => function_env
                        .and_then(crate::function_intrinsic_prototype_slot)
                        .or_else(|| function.effective_internal_prototype()),
                };
            }
            Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
            None => return Ok(None),

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
        }
    }
}

/// Whether any prototype reachable from `slot` is a Proxy, so that a set/get
/// over an ordinary chain must defer to the proxy-aware slow path.
pub(super) fn prototype_chain_has_proxy(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    loop {
        match current {
            Some(crate::Prototype::Proxy(_)) => return true,
            Some(crate::Prototype::Object(object)) => current = object.prototype_slot(),
            Some(crate::Prototype::Array(array)) => {
                current = array.effective_prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                current = function.effective_internal_prototype();
            }
            None => return false,

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();
                current = object.prototype_slot()
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();
                current = object.prototype_slot()
            }
        }
    }
}

/// Whether descriptor flattening would skip an observable or newly first-class
/// prototype node. Ordinary object/function chains stay on the compact set
/// path; arrays, Proxies, and module namespaces use recursive OrdinarySet.
pub(super) fn prototype_chain_needs_recursive_set(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    loop {
        match current {
            Some(crate::Prototype::Array(_) | crate::Prototype::Proxy(_)) => return true,
            Some(crate::Prototype::Object(object)) => {
                if object.is_module_namespace_exotic() {
                    return true;
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                current = function.effective_internal_prototype();
            }
            None => return false,

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                if object.is_module_namespace_exotic() {
                    return true;
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                if object.is_module_namespace_exotic() {
                    return true;
                }
                current = object.prototype_slot();
            }
        }
    }
}

/// Whether any object in a non-standard prototype chain can affect an indexed
/// assignment. Ordinary objects expose an O(1) own-index count; unusual exotic
/// nodes fail closed so the caller uses the fully observable `[[Set]]` path.
pub(super) fn prototype_chain_has_index_hazard(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    loop {
        match current {
            Some(crate::Prototype::Object(object)) => {
                if object.is_module_namespace_exotic()
                    || object.has_own_index_property()
                    || crate::typed_array::is_typed_array_object(&object)
                {
                    return true;
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Array(_)) => return true,
            Some(crate::Prototype::Function(_) | crate::Prototype::Proxy(_)) => return true,
            None => return false,

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                if object.is_module_namespace_exotic()
                    || object.has_own_index_property()
                    || crate::typed_array::is_typed_array_object(&object)
                {
                    return true;
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                if object.is_module_namespace_exotic()
                    || object.has_own_index_property()
                    || crate::typed_array::is_typed_array_object(&object)
                {
                    return true;
                }
                current = object.prototype_slot();
            }
        }
    }
}

/// Whether any prototype reachable from `slot` is a typed array. A typed array
/// in the chain owns canonical numeric indices through its exotic `[[Set]]`
/// (an invalid index returns true without writing or consulting the rest of the
/// chain), so an ordinary set must defer to the recursive OrdinarySet.
pub(super) fn prototype_chain_has_typed_array(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    loop {
        match current {
            Some(crate::Prototype::Object(object)) => {
                if crate::typed_array::is_typed_array_object(&object) {
                    return true;
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Array(array)) => {
                current = array.effective_prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                current = function.effective_internal_prototype();
            }
            Some(crate::Prototype::Proxy(_)) | None => return false,

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                if crate::typed_array::is_typed_array_object(&object) {
                    return true;
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                if crate::typed_array::is_typed_array_object(&object) {
                    return true;
                }
                current = object.prototype_slot();
            }
        }
    }
}

/// Symbol-keyed counterpart to [`ordinary_chain_property`].
pub(super) fn ordinary_chain_symbol_property(
    object: &ObjectRef,
    symbol: &ObjectRef,
) -> Result<Option<Property>, ProxyInChain> {
    let mut current = Some(crate::Prototype::Object(object.clone()));
    loop {
        match current {
            Some(crate::Prototype::Object(object)) => {
                // Module namespace [[Set]] rejects every property key, even an
                // absent Symbol. Descriptor flattening would lose that exotic
                // behavior and incorrectly create a property on the receiver.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if let Some(property) = object.own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Array(array)) => {
                if let Some(property) = array.array().own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = array.effective_prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                if let Some(property) = function.own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = function.effective_internal_prototype();
            }
            Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
            None => return Ok(None),

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                // Module namespace [[Set]] rejects every property key, even an
                // absent Symbol. Descriptor flattening would lose that exotic
                // behavior and incorrectly create a property on the receiver.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if let Some(property) = object.own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                // Module namespace [[Set]] rejects every property key, even an
                // absent Symbol. Descriptor flattening would lose that exotic
                // behavior and incorrectly create a property on the receiver.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if let Some(property) = object.own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
        }
    }
}

pub(super) fn get_property(
    object: Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Array(elements) if key.eq_str("length") => {
            Ok(Value::number(elements.len() as f64))
        }
        crate::ValueOwned::Array(elements) => property_value_key(
            Value::array(elements),
            &PropertyKey::String(key.clone()),
            env,
        ),
        crate::ValueOwned::Function(function) => property_value_key(
            Value::function(function),
            &PropertyKey::String(key.clone()),
            env,
        ),
        crate::ValueOwned::String(value) if key.eq_str("length") => {
            Ok(Value::number(value.len_units() as f64))
        }
        crate::ValueOwned::String(value) => {
            if let Some(ascii) = key.as_ascii()
                && let Some(value) = string::string_property(&value, ascii)
            {
                return Ok(value);
            }
            let receiver = Value::string(value);
            property_value_key_with_receiver(
                receiver.clone(),
                &PropertyKey::String(key.clone()),
                receiver,
                env,
            )
        }
        object @ (crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)) => {
            let object = object.into_value();
            property_value_key_with_receiver(
                object.clone(),
                &PropertyKey::String(key.clone()),
                object,
                env,
            )
        }
        object @ (crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)
        | crate::ValueOwned::Object(_)) => {
            property_value_key(object.into_value(), &PropertyKey::String(key.clone()), env)
        }
        crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: Cannot read properties of undefined (reading '{key}')"),
        }),
        crate::ValueOwned::Null => Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: Cannot read properties of null (reading '{key}')"),
        }),
    }
}

pub(super) fn get_property_key(
    object: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match key {
        PropertyKey::String(key) => get_property(object, key, env),
        PropertyKey::Symbol(_) => property_value_key(object, key, env),
    }
}

pub(super) fn delete_property_key(
    object: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match key {
        PropertyKey::String(key) => delete_property(object, key, env),
        PropertyKey::Symbol(symbol) => delete_symbol_property(object, symbol, env),
    }
}

fn delete_property(
    object: Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            Ok(Value::boolean(true))
        }
        crate::ValueOwned::Object(object) => {
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
                && let crate::typed_array::IndexedDelete::Handled(success) =
                    crate::typed_array::delete_indexed_element(&object, ascii)
            {
                return Ok(Value::boolean(success));
            }
            let deleted = object.delete_own_property_js(key);
            if deleted {
                env.forget_deleted_global_object_js_property(&object, key);
            }
            Ok(Value::boolean(deleted))
        }
        crate::ValueOwned::Proxy(proxy) => Ok(Value::boolean(crate::proxy::proxy_delete_property(
            proxy,
            &PropertyKey::String(key.clone()),
            env,
        )?)),
        crate::ValueOwned::Map(map) => Ok(Value::boolean(map.object().delete_own_property_js(key))),
        crate::ValueOwned::Set(set) => Ok(Value::boolean(set.object().delete_own_property_js(key))),
        crate::ValueOwned::Array(elements) => Ok(Value::boolean(
            if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key) {
                elements.delete_index(index)
            } else {
                elements.delete_js_property(key)
            },
        )),
        crate::ValueOwned::Function(function) => Ok(Value::boolean(
            function_delete_own_js_property(&function, key),
        )),
        crate::ValueOwned::String(s) => {
            // String objects have non-configurable indexed character properties.
            if let Some(index) = key.as_ascii().and_then(|ascii| {
                (!ascii.is_empty()
                    && ascii.bytes().all(|b| b.is_ascii_digit())
                    && (ascii.len() == 1 || !ascii.starts_with('0')))
                .then(|| ascii.parse::<usize>().ok())
                .flatten()
            }) {
                Ok(Value::boolean(index >= s.len_units()))
            } else {
                Ok(Value::boolean(true))
            }
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot delete property of null or undefined".to_owned(),
        }),
        _ => Ok(Value::boolean(true)),
    }
}

fn delete_symbol_property(
    object: Value,
    symbol: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            Ok(Value::boolean(true))
        }
        crate::ValueOwned::Object(object) => {
            Ok(Value::boolean(object.delete_own_symbol_property(symbol)))
        }
        crate::ValueOwned::Proxy(proxy) => Ok(Value::boolean(crate::proxy::proxy_delete_property(
            proxy,
            &PropertyKey::Symbol(symbol.clone()),
            env,
        )?)),
        crate::ValueOwned::Map(map) => Ok(Value::boolean(
            map.object().delete_own_symbol_property(symbol),
        )),
        crate::ValueOwned::Set(set) => Ok(Value::boolean(
            set.object().delete_own_symbol_property(symbol),
        )),
        crate::ValueOwned::Function(function) => Ok(Value::boolean(
            function_delete_own_symbol_property(&function, symbol),
        )),
        crate::ValueOwned::Array(elements) => {
            Ok(Value::boolean(elements.delete_own_symbol_property(symbol)))
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot delete property of null or undefined".to_owned(),
        }),
        _ => Ok(Value::boolean(true)),
    }
}

#[inline(always)]
fn is_fast_enumerable_ordinary(object: &ObjectRef) -> bool {
    !object.is_module_namespace_exotic()
        && !crate::typed_array::is_typed_array_object(object)
        && !crate::symbol::is_symbol_primitive(object)
        && !object.has_string_indices()
}

/// Fast path for `EnumerateObjectProperties` on ordinary objects whose
/// prototype chain contains only ordinary objects (no Proxy, TypedArray,
/// module namespace, Array, Function, or String wrapper).
///
/// - When every prototype above `object` has zero enumerable string keys
///   (e.g. `Object.prototype -> null` or `null`), returns `object`'s own
///   enumerable string keys directly without allocating `NameSet<JsString>`.
/// - When a prototype in the ordinary chain has enumerable string keys and all
///   layers share one `AtomDomain`, deduplicates by integer `KeyId`.
pub(super) fn enumerable_keys_ordinary_fast(value: &Value) -> Option<Vec<Value>> {
    let object = value.as_object()?;
    if !is_fast_enumerable_ordinary(object) {
        return None;
    }
    let mut has_proto_enumerable = false;
    let mut current = object.prototype_slot();
    let mut depth = 0usize;
    while let Some(proto) = current {
        depth += 1;
        if depth > 64 {
            return None;
        }
        let crate::Prototype::Object(node) = proto else {
            return None;
        };
        if !is_fast_enumerable_ordinary(&node) {
            return None;
        }
        if node.has_any_enumerable_string_key() {
            has_proto_enumerable = true;
        }
        current = node.prototype_slot();
    }
    if !has_proto_enumerable {
        return Some(object.own_enumerable_string_values());
    }
    enumerable_keys_ordinary_chain_key_id(object)
}

#[cold]
#[inline(never)]
fn enumerable_keys_ordinary_chain_key_id(object: &ObjectRef) -> Option<Vec<Value>> {
    let domain = object.domain();
    let mut check = object.prototype_slot();
    while let Some(crate::Prototype::Object(node)) = check {
        if !node.with_named(|store| store.domain().ptr_eq(&domain)) {
            return None;
        }
        check = node.prototype_slot();
    }
    let mut keys: Vec<Value> = Vec::new();
    let mut seen: crate::value::name_hash::NameSet<crate::property::atom::KeyId> = <_>::default();
    let mut current = Some(object.clone());
    while let Some(node) = current {
        let next = match node.prototype_slot() {
            Some(crate::Prototype::Object(parent)) => Some(parent),
            None => None,
            Some(_) => return None,
        };
        if next.is_none() {
            if node.has_any_enumerable_string_key() {
                node.with_named(|store| {
                    store.for_each_own_string_key_ordered(|key_id, text, enumerable| {
                        if enumerable && !seen.contains(&key_id) {
                            keys.push(Value::string(text.clone()));
                        }
                    });
                });
            }
            break;
        }
        node.with_named(|store| {
            store.for_each_own_string_key_ordered(|key_id, text, enumerable| {
                if seen.insert(key_id) && enumerable {
                    keys.push(Value::string(text.clone()));
                }
            });
        });
        current = next;
    }
    Some(keys)
}

// JsString Eq/Hash depend solely on immutable code units, never on memoized caches.
#[allow(clippy::mutable_key_type)]
pub(super) fn enumerable_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if let Some(fast) = enumerable_keys_ordinary_fast(&value) {
        return Ok(fast);
    }
    // EnumerateObjectProperties walks the prototype chain, collecting each
    // layer's enumerable own string keys (shadowing already-seen names). An
    // exotic Proxy in the chain is consulted through its ownKeys /
    // getOwnPropertyDescriptor / getPrototypeOf traps.
    let mut keys: Vec<JsString> = Vec::new();
    // Shadowing is decided per key, so the already-seen set is consulted once
    // per property of every layer. A linear scan made enumerating an object
    // quadratic in its property count.
    let mut seen: crate::value::name_hash::NameSet<JsString> = <_>::default();
    // ForIn/OfHeadEvaluation applies ToObject to anything but null and
    // undefined: `for (i in "ab")` visits the wrapper's index keys.
    let mut current = match value.into_owned() {
        value @ (crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)) => {
            crate::object::boxed_primitive(value.into_value(), env).unwrap_or(Value::null())
        }
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            crate::object::boxed_primitive(Value::object(object), env).unwrap_or(Value::null())
        }
        value => value.into_value(),
    };
    loop {
        let prototype = match (current).view() {
            crate::ValueView::Proxy(proxy) => {
                proxy_enumerable_layer(proxy.clone(), &mut keys, &mut seen, env)?
            }
            // An ordinary object's layer comes straight from its storage: its
            // own keys cannot change while they are read, and the enumerable
            // flag is all the walk needs from each descriptor. A prototype
            // with a library's methods on it (`Object.prototype.toJSONString`)
            // is walked for every object a `for-in` visits.
            crate::ValueView::Object(object)
                if !object.is_module_namespace_exotic()
                    && !crate::typed_array::is_typed_array_object(object) =>
            {
                for (key, enumerable) in object.own_string_keys_with_enumerability() {
                    if !seen.contains(&key) {
                        if enumerable {
                            keys.push(key.clone());
                        }
                        seen.insert(key);
                    }
                }
                crate::value_prototype_slot(current.clone(), env)
                    .map(|slot| slot.to_value())
                    .unwrap_or(Value::null())
            }
            crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_) => {
                for key in own_string_keys(&current) {
                    if !seen.contains(&key) {
                        let property_key = PropertyKey::String(key.clone());
                        if let Some(property) = crate::object::own_property_descriptor_key(
                            current.clone(),
                            &property_key,
                            env,
                        )? {
                            if property.enumerable {
                                keys.push(key.clone());
                            }
                            seen.insert(key);
                        }
                    }
                }
                crate::value_prototype_slot(current.clone(), env)
                    .map(|slot| slot.to_value())
                    .unwrap_or(Value::null())
            }
            crate::ValueView::Null | crate::ValueView::Undefined => break,
            _ => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "for-in target is not enumerable".to_owned(),
                });
            }
        };
        match prototype.into_owned() {
            crate::ValueOwned::Null | crate::ValueOwned::Undefined => break,
            next => {
                let next = next.into_value();
                current = next
            }
        }
    }
    Ok(keys.into_iter().map(Value::string).collect())
}

/// The ordinary own string key list for a prototype-chain layer. The caller
/// observes each key through `[[GetOwnProperty]]`, which matters for module
/// namespace TDZ bindings.
fn own_string_keys(value: &Value) -> Vec<JsString> {
    match value.view() {
        crate::ValueView::Object(object) => {
            if crate::typed_array::is_typed_array_object(object) {
                crate::typed_array::typed_array_own_property_names(object)
            } else {
                object.own_property_names()
            }
        }
        crate::ValueView::Array(elements) => {
            let mut keys: Vec<_> = (0..elements.len())
                .filter(|index| elements.has_index(*index))
                .map(|index| JsString::from(index.to_string()))
                .collect();
            keys.extend(elements.property_keys());
            keys
        }
        crate::ValueView::Function(function) => function_own_property_names(function),
        crate::ValueView::Map(map) => map.object().own_property_names(),
        crate::ValueView::Set(set) => set.object().own_property_names(),
        _ => Vec::new(),
    }
}

/// Collects a Proxy layer's enumerable own string keys via its ownKeys and
/// getOwnPropertyDescriptor traps, returning the proxy's [[GetPrototypeOf]] so
/// the caller can continue up the chain.
#[allow(clippy::mutable_key_type)]
fn proxy_enumerable_layer(
    proxy: crate::proxy::ProxyRef,
    keys: &mut Vec<JsString>,
    seen: &mut crate::value::name_hash::NameSet<JsString>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    for key in crate::proxy::proxy_own_keys(proxy.clone(), env)? {
        let PropertyKey::String(name) = key else {
            continue; // for-in ignores symbol keys.
        };
        let property_key = PropertyKey::String(name.clone());
        let descriptor = crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            &property_key,
            env,
            |target, env| crate::object::own_property_descriptor_key(target, &property_key, env),
        )?;
        if let Some(property) = descriptor {
            if !seen.contains(&name) {
                if property.enumerable {
                    keys.push(name.clone());
                }
                seen.insert(name);
            }
        }
    }
    crate::proxy::proxy_get_prototype_of(proxy, env)
}

pub(super) fn fast_number_binary(left: &Value, op: BinaryOp, right: &Value) -> Option<Value> {
    let (Some(left), Some(right)) = (left.as_number(), right.as_number()) else {
        return None;
    };
    fast_number_binary_numbers(left, op, right)
}

#[inline(never)]
fn fast_number_rem_f64(left: f64, right: f64) -> f64 {
    let li = left as i32;
    let ri = right as i32;
    if li >= 0 && (li as f64).to_bits() == left.to_bits() && ri != 0 && (ri as f64) == right {
        let u = li as u32;
        let d = ri.unsigned_abs();
        if d.is_power_of_two() {
            f64::from(u & (d - 1))
        } else if d == 3 {
            f64::from(u % 3)
        } else {
            f64::from(u % d)
        }
    } else {
        number_remainder_cold(left, right)
    }
}

#[cold]
#[inline(never)]
fn number_remainder_cold(left: f64, right: f64) -> f64 {
    crate::operations::number_remainder(left, right)
}

#[cold]
#[inline(never)]
fn fast_number_pow_f64(left: f64, right: f64) -> f64 {
    crate::operations::number_exponentiate(left, right)
}

/// Evaluates a binary operation on two ECMAScript `Number`s and writes the
/// result directly into `dst` via typed `store_number_slot` / `store_bool_slot`
/// helpers. Keeping numeric and boolean writes separate prevents LLVM from
/// merging `Value::Number(f64)` and `Value::Boolean(bool)` into an overlapping
/// 15-byte unaligned store (`movq +8` + `movq +1`), and giving each bitwise op
/// its own arm avoids a second nested indirect jump table.
/// Evaluates a numeric binary op directly from its raw 5-bit `RegInst::flags`
/// encoding (matching `reg_code::encode_binary_op`), avoiding redundant enum
/// clamping (`decode_binary_op`) on the hot dispatch path.
#[inline(always)]
fn eval_number_binary_code_with(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
    store_num: impl FnOnce(&mut Value, f64),
) -> bool {
    let num = match op_code {
        0 => left + right,
        1 => left - right,
        2 => left * right,
        3 => left / right,
        4 => fast_number_rem_f64(left, right),
        5 => fast_number_pow_f64(left, right),
        6 | 7 | 8 | 13 | 14 | 15 => {
            let l = super::vm::unchecked::to_int32_fast(left);
            let r = super::vm::unchecked::to_int32_fast(right);
            if op_code >= 13 {
                if op_code == 13 {
                    f64::from(l & r)
                } else if op_code == 14 {
                    f64::from(l ^ r)
                } else {
                    f64::from(l | r)
                }
            } else {
                let shift = (r as u32) & 0x1f;
                if op_code == 6 {
                    f64::from(l << shift)
                } else if op_code == 7 {
                    f64::from(l >> shift)
                } else {
                    f64::from((l as u32) >> shift)
                }
            }
        }
        9 | 10 => {
            super::frame_bank::store_bool_slot(dst, left == right);
            return true;
        }
        11 | 12 => {
            super::frame_bank::store_bool_slot(dst, left != right);
            return true;
        }
        16 => {
            super::frame_bank::store_bool_slot(dst, left < right);
            return true;
        }
        17 => {
            super::frame_bank::store_bool_slot(dst, left <= right);
            return true;
        }
        18 => {
            super::frame_bank::store_bool_slot(dst, left > right);
            return true;
        }
        19 => {
            super::frame_bank::store_bool_slot(dst, left >= right);
            return true;
        }
        _ => return false,
    };
    store_num(dst, num);
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_binary_code_into(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
) -> bool {
    eval_number_binary_code_with(
        dst,
        left,
        op_code,
        right,
        super::frame_bank::store_number_slot,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_binary_code_into_pinned(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
    num_off: crate::value::DoubleOffset,
) -> bool {
    eval_number_binary_code_with(dst, left, op_code, right, |slot, num| {
        super::frame_bank::store_number_slot_pinned(slot, num, num_off);
    })
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_binary_into(
    dst: &mut Value,
    left: f64,
    op: BinaryOp,
    right: f64,
) -> bool {
    eval_number_binary_code_into(dst, left, super::reg_code::encode_binary_op(op), right)
}

/// Evaluates a binary operation whose operands are already known to be
/// ECMAScript Numbers. Used by non-hot slow-path helpers.
pub(crate) fn fast_number_binary_numbers(left: f64, op: BinaryOp, right: f64) -> Option<Value> {
    let mut out = Value::undefined();
    if eval_number_binary_into(&mut out, left, op, right) {
        Some(out)
    } else {
        None
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_unary_into<'s>(
    regs: &mut super::vm::unchecked::RegWindow<'s, '_>,
    dst: super::vm::unchecked::Reg<'s>,
    src: super::vm::unchecked::Reg<'s>,
    op: UnaryOp,
    src_is_local: bool,
    num_off: crate::value::DoubleOffset,
) -> bool {
    match op {
        UnaryOp::Not => {
            let result = !crate::is_truthy(regs.get(src));
            if !src_is_local && dst != src {
                super::frame_bank::clear_slot_cold(regs.get_mut(src));
            }
            super::frame_bank::store_bool_slot(regs.get_mut(dst), result);
            return true;
        }
        UnaryOp::Void => {
            if !src_is_local && dst != src {
                super::frame_bank::clear_slot_cold(regs.get_mut(src));
            }
            super::frame_bank::clear_slot(regs.get_mut(dst));
            return true;
        }
        _ => {}
    }
    let Some(number) = regs.get(src).as_number_pinned(num_off) else {
        return false;
    };
    let result = match op {
        UnaryOp::Plus => number,
        UnaryOp::Minus => -number,
        UnaryOp::BitwiseNot => f64::from(!super::vm::unchecked::to_int32_fast(number)),
        _ => return false,
    };
    super::frame_bank::store_number_slot_pinned(regs.get_mut(dst), result, num_off);
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn fast_number_unary(op: UnaryOp, argument: &Value) -> Option<Value> {
    match op {
        UnaryOp::Not => return Some(Value::boolean(!crate::is_truthy(argument))),
        UnaryOp::Void => return Some(Value::undefined()),
        _ => {}
    }
    let number = argument.as_number()?;
    let value = match op {
        UnaryOp::Plus => Value::number(number),
        UnaryOp::Minus => Value::number(-number),
        UnaryOp::BitwiseNot => {
            Value::number(f64::from(!super::vm::unchecked::to_int32_fast(number)))
        }
        _ => return None,
    };
    Some(value)
}

/// Returns the value as an array index when it is a non-negative integer that
/// fits the array-index range (`< 2^32 - 1`). Used to take the dense-store fast
/// path for `array[i] = x` without round-tripping the index through a string.
#[inline(always)]
pub(super) fn array_index_from_number(number: f64) -> Option<usize> {
    let idx = number as i64;
    if (idx as f64) == number && (idx as u64) < (u32::MAX as u64) {
        Some(idx as usize)
    } else {
        None
    }
}

#[cold]
#[inline(never)]
pub(super) fn fast_get_named_blocked_object_into(
    realm: &crate::context::Realm,
    bytecode: &super::ir::Bytecode,
    object: &Value,
    site: &super::reg_code::NamedGetSite,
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
