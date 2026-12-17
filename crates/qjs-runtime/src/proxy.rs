use std::{
    cell::{Cell, RefCell},
    fmt,
};

use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    has_property_key, is_truthy,
    private::{PrivateState, PrivateStorage},
    property_value, property_value_key_with_receiver, to_length_with_env,
    value::heap_rc::{HeapRc, HeapWeak},
};

#[repr(transparent)]
#[derive(Clone)]
pub struct ProxyRef {
    inner: HeapRc<ProxyData>,
}

#[derive(Clone)]
pub(crate) struct ProxyWeakRef(HeapWeak<ProxyData>);
impl ProxyWeakRef {
    pub(crate) fn upgrade(&self) -> Option<ProxyRef> {
        self.0.upgrade().map(|inner| ProxyRef { inner })
    }
    pub(crate) fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }
    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        self.0.strong_count()
    }
    #[inline]
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
    #[inline]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapWeak::ptr_eq(&self.0, &other.0)
    }
    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot()
    }
}
impl std::fmt::Debug for ProxyWeakRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProxyWeakRef(..)")
    }
}

pub(crate) struct ProxyData {
    state: RefCell<Option<ProxyState>>,
    private_state: RefCell<PrivateState>,
    domain: Option<crate::property::atom::AtomDomain>,
    /// Whether the proxy exposes `[[Call]]`/`[[Construct]]`. ProxyCreate fixes
    /// these from the target's callability at creation, and they survive
    /// revocation (so `typeof` of a revoked function proxy stays `"function"`).
    callable: bool,
    constructor: bool,
    orphan_sweep: Cell<bool>,
}

struct ProxyState {
    target: Value,
    handler: Value,
}

impl ProxyData {
    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        if let Some(mut state) = self.state.get_mut().take() {
            crate::value::teardown::defer_if_last(&mut state.target, &mut pending);
            crate::value::teardown::defer_if_last(&mut state.handler, &mut pending);
        }
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
        if let Some(domain) = self.domain.take() {
            crate::gc::sweep_orphaned_domain(&domain);
        }
    }
}

impl Drop for ProxyData {
    fn drop(&mut self) {
        if self.orphan_sweep.get() {
            self.drop_orphaned();
            return;
        }
        let mut pending = Vec::new();
        if let Some(mut state) = self.state.get_mut().take() {
            crate::value::teardown::defer_if_last(&mut state.target, &mut pending);
            crate::value::teardown::defer_if_last(&mut state.handler, &mut pending);
        }
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
}

impl fmt::Debug for ProxyRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ProxyRef").finish_non_exhaustive()
    }
}

fn value_atom_domain(value: &Value) -> Option<crate::property::atom::AtomDomain> {
    match value.view() {
        crate::ValueView::Object(o) => Some(o.domain()),
        crate::ValueView::Array(a) => a.domain(),
        crate::ValueView::Function(f) => f.realm().map(|r| r.atoms().clone()),
        crate::ValueView::Map(m) => Some(m.object_ref().domain()),
        crate::ValueView::Set(s) => Some(s.object_ref().domain()),
        crate::ValueView::Proxy(p) => p.inner.domain.clone(),
        _ => None,
    }
}

impl ProxyRef {
    pub(crate) fn new(target: Value, handler: Value) -> Self {
        let callable = target_is_callable(&target);
        let constructor = target_is_constructor(&target);
        let domain = value_atom_domain(&target).or_else(|| value_atom_domain(&handler));
        let proxy = Self {
            inner: HeapRc::new(ProxyData {
                state: RefCell::new(Some(ProxyState { target, handler })),
                private_state: RefCell::new(PrivateState::default()),
                domain: domain.clone(),
                callable,
                constructor,
                orphan_sweep: Cell::new(false),
            }),
        };
        if let Some(domain) = &domain {
            domain.gc().register_proxy(&proxy);
        }
        proxy
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<ProxyData> {
        self.inner
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<ProxyData>) -> Self {
        Self { inner }
    }

    pub(crate) fn downgrade(&self) -> ProxyWeakRef {
        ProxyWeakRef(HeapRc::downgrade(&self.inner))
    }
    pub(crate) fn strong_count(&self) -> usize {
        HeapRc::strong_count(&self.inner)
    }
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapRc::ptr_eq(&self.inner, &other.inner)
    }

    /// Identity of the shared storage, for hashing this reference as a key.
    pub(crate) fn address(&self) -> usize {
        HeapRc::as_ptr(&self.inner) as usize
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        HeapRc::gc_slot(&self.inner)
    }

    #[inline(always)]
    pub(crate) fn set_gc_slot(&self, slot: u32) {
        HeapRc::set_gc_slot(&self.inner, slot);
    }

    pub(crate) fn target(&self) -> Value {
        self.target_result().unwrap_or(Value::undefined())
    }

    pub(crate) fn target_result(&self) -> Result<Value, RuntimeError> {
        self.inner
            .state
            .borrow()
            .as_ref()
            .map(|state| state.target.clone())
            .ok_or_else(revoked_proxy_error)
    }

    pub(crate) fn handler_result(&self) -> Result<Value, RuntimeError> {
        self.inner
            .state
            .borrow()
            .as_ref()
            .map(|state| state.handler.clone())
            .ok_or_else(revoked_proxy_error)
    }

    pub(crate) fn revoke(&self) {
        *self.inner.state.borrow_mut() = None;
    }

    pub(crate) fn is_last_reference(&self) -> bool {
        HeapRc::strong_count(&self.inner) == 1
    }

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = HeapRc::into_inner(self.inner) {
            if let Some(mut state) = data.state.get_mut().take() {
                crate::value::teardown::defer_if_last(&mut state.target, pending);
                crate::value::teardown::defer_if_last(&mut state.handler, pending);
            }
        }
    }

    pub(crate) fn arm_orphan_sweep(&self) {
        self.inner.orphan_sweep.set(true);
    }

    #[inline]
    pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
        self.inner
            .domain
            .as_ref()
            .is_none_or(|proxy_domain| proxy_domain.ptr_eq(domain))
    }

    #[cold]
    pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
        self.inner.domain.clone()
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(state) = self.inner.state.try_borrow()
            && let Some(state) = state.as_ref()
        {
            visitor.visit_value(&state.target);
            visitor.visit_value(&state.handler);
        }
        if let Ok(private_state) = self.inner.private_state.try_borrow() {
            visitor.visit_private_state(&private_state);
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.inner.orphan_sweep.set(false);
        if let Ok(mut slot) = self.inner.state.try_borrow_mut()
            && let Some(mut state) = slot.take()
        {
            crate::value::teardown::defer_if_last(&mut state.target, pending);
            crate::value::teardown::defer_if_last(&mut state.handler, pending);
        }
        if let Ok(mut ps) = self.inner.private_state.try_borrow_mut() {
            ps.storage = None;
            ps.environment = None;
        }
    }

    /// Returns this Proxy exotic object's private-name storage, creating it on
    /// first use. Private fields are stored on the Proxy receiver itself, not
    /// on its target through the handler.
    pub(crate) fn private_storage(&self) -> PrivateStorage {
        self.inner
            .private_state
            .borrow_mut()
            .storage
            .get_or_insert_with(PrivateStorage::new)
            .clone()
    }
}

pub(crate) fn install_proxy(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    _object_prototype: ObjectRef,
) {
    let proxy_function =
        Function::new_native(Some("Proxy"), 2, NativeFunction::Proxy, true, env.realm());
    // `Proxy` is constructable but exposes no own `prototype`; the generic
    // native builder adds a (now non-configurable) one, so remove it directly.
    proxy_function.remove_own_property_unchecked("prototype");
    proxy_function.define_property(
        "revocable".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("revocable"),
            2,
            NativeFunction::ProxyRevocable,
            false,
            env.realm(),
        ))),
    );
    let proxy_value = Value::function(proxy_function);
    env.insert_realm("Proxy".to_owned(), proxy_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Proxy".to_owned(), proxy_value);
    }
}

pub(crate) fn native_proxy(
    argument_values: &[Value],
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Proxy constructor requires new".to_owned(),
        });
    }
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let handler = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_proxy_object_target(&target) || !is_proxy_object_target(&handler) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Proxy target and handler must be objects".to_owned(),
        });
    }
    Ok(Value::proxy(ProxyRef::new(target, handler)))
}

pub(crate) fn native_proxy_revocable(
    realm: &crate::function::Realm,
    argument_values: &[Value],
    domain: &crate::property::atom::AtomDomain,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let handler = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_proxy_object_target(&target) || !is_proxy_object_target(&handler) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Proxy target and handler must be objects".to_owned(),
        });
    }

    let proxy = ProxyRef::new(target, handler);
    // The revocation function is anonymous: its `name` is the empty string
    // (ECMA-262 28.2.2.1, CreateBuiltinFunction with name "").
    let revoke = Function::new_native(Some(""), 0, NativeFunction::ProxyRevoke, false, realm);
    revoke.define_property(
        "[[RevocableProxy]]".to_owned(),
        Property::non_enumerable(Value::proxy(proxy.clone())),
    );

    Ok(Value::object(ObjectRef::new_ordered(
        vec![
            ("proxy".to_owned(), Value::proxy(proxy)),
            ("revoke".to_owned(), Value::function(revoke)),
        ],
        domain,
    )))
}

pub(crate) fn native_proxy_revoke(function: &Function) -> Result<Value, RuntimeError> {
    if let Some(Property { value, .. }) = function.own_property("[[RevocableProxy]]")
        && let Some(proxy) = value.as_proxy()
    {
        proxy.revoke();
        function.define_property(
            "[[RevocableProxy]]".to_owned(),
            Property::non_enumerable(Value::undefined()),
        );
    }
    Ok(Value::undefined())
}

pub(crate) fn proxy_get(
    proxy: ProxyRef,
    key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "get", env)? else {
        return property_value_key_with_receiver(target, key, receiver, env);
    };
    let result = call_function(
        trap,
        handler,
        vec![target.clone(), property_key_to_value(key), receiver],
        env,
        false,
    )?;
    // The trap result must agree with a non-configurable target property: a
    // non-writable data property's exact value, or undefined for an accessor
    // with no getter.
    if let Some(target_descriptor) =
        crate::object::observable_own_property_descriptor(target, key, env)?
        && !target_descriptor.configurable
    {
        if target_descriptor.is_accessor() {
            if target_descriptor.getter().is_none()
                && !matches!(result.view(), crate::ValueView::Undefined)
            {
                return Err(invariant_error(
                    "get trap returned a value for a non-configurable accessor without a getter",
                ));
            }
        } else if !target_descriptor.writable && !result.same_value(&target_descriptor.value) {
            return Err(invariant_error(
                "get trap returned a value differing from a non-configurable non-writable target property",
            ));
        }
    }
    Ok(result)
}

pub(crate) fn proxy_has(
    proxy: ProxyRef,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "has", env)? else {
        return has_property_key(target, env, key);
    };
    let result = call_function(
        trap,
        handler,
        vec![target.clone(), property_key_to_value(key)],
        env,
        false,
    )?;
    if !is_truthy(&result) {
        // A false result may not hide a property the target cannot drop: a
        // non-configurable own property, or any own property of a
        // non-extensible target.
        if let Some(target_descriptor) =
            crate::object::observable_own_property_descriptor(target.clone(), key, env)?
        {
            if !target_descriptor.configurable {
                return Err(invariant_error(
                    "has trap returned false for a non-configurable target property",
                ));
            }
            if !crate::object::value_is_extensible(&target, env)? {
                return Err(invariant_error(
                    "has trap returned false for a property of a non-extensible target",
                ));
            }
        }
    }
    Ok(is_truthy(&result))
}

pub(crate) fn proxy_set(
    proxy: ProxyRef,
    key: &PropertyKey,
    value: Value,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "set", env)? else {
        return crate::reflect::ordinary_set(target, key, value, receiver, env);
    };
    let result = call_function(
        trap,
        handler,
        vec![
            target.clone(),
            property_key_to_value(key),
            value.clone(),
            receiver,
        ],
        env,
        false,
    )?;
    if is_truthy(&result) {
        // A successful set may not contradict a non-configurable target
        // property: a non-writable data property keeps its value, and an
        // accessor with no setter cannot be assigned.
        if let Some(target_descriptor) =
            crate::object::observable_own_property_descriptor(target, key, env)?
            && !target_descriptor.configurable
        {
            if target_descriptor.is_accessor() {
                if target_descriptor.setter().is_none() {
                    return Err(invariant_error(
                        "set trap succeeded on a non-configurable accessor without a setter",
                    ));
                }
            } else if !target_descriptor.writable && !value.same_value(&target_descriptor.value) {
                return Err(invariant_error(
                    "set trap changed a non-configurable non-writable target property",
                ));
            }
        }
    }
    Ok(is_truthy(&result))
}

pub(crate) fn proxy_delete_property(
    proxy: ProxyRef,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "deleteProperty", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_delete_property(inner.clone(), key, env);
        }
        return Ok(ordinary_delete_property(target, key));
    };
    let result = call_function(
        trap,
        handler,
        vec![target.clone(), property_key_to_value(key)],
        env,
        false,
    )?;
    if is_truthy(&result)
        && let Some(target_descriptor) =
            crate::object::observable_own_property_descriptor(target.clone(), key, env)?
    {
        // A reported deletion may not drop a property the target keeps: a
        // non-configurable property, or any property of a non-extensible target.
        if !target_descriptor.configurable {
            return Err(invariant_error(
                "deleteProperty trap reported deleting a non-configurable target property",
            ));
        }
        if !crate::object::value_is_extensible(&target, env)? {
            return Err(invariant_error(
                "deleteProperty trap reported deleting a property of a non-extensible target",
            ));
        }
    }
    Ok(is_truthy(&result))
}

/// `[[DefineOwnProperty]]` for an exotic Proxy: invoke the `defineProperty`
/// trap with `(target, key, descriptorObject)`. When the trap is absent the
/// definition forwards to the target through `forward`. On a truthy trap
/// return, the target-consistency invariants are enforced.
pub(crate) fn proxy_define_property(
    proxy: ProxyRef,
    key: &PropertyKey,
    descriptor: &crate::object::PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
    forward: impl FnOnce(Value, &mut crate::context::Context<'_>) -> Result<bool, RuntimeError>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "defineProperty", env)? else {
        return forward(target, env);
    };
    let descriptor_object = Value::object(crate::object::property_descriptor_record_object(
        descriptor, env,
    ));
    let result = call_function(
        trap,
        handler,
        vec![
            target.clone(),
            property_key_to_value(key),
            descriptor_object,
        ],
        env,
        false,
    )?;
    if !is_truthy(&result) {
        return Ok(false);
    }

    // Target-consistency invariants (ECMA-262 10.5.6).
    let target_descriptor =
        crate::object::observable_own_property_descriptor(target.clone(), key, env)?;
    let extensible_target = crate::object::value_is_extensible(&target, env)?;
    let setting_config_false = descriptor.configurable_field() == Some(false);
    match target_descriptor {
        None => {
            if !extensible_target {
                return Err(invariant_error(
                    "defineProperty trap added a property to a non-extensible target",
                ));
            }
            if setting_config_false {
                return Err(invariant_error(
                    "defineProperty trap defined a non-configurable property absent on the target",
                ));
            }
        }
        Some(existing) => {
            if !descriptor.is_compatible_for_proxy_define(Some(&existing), extensible_target) {
                return Err(invariant_error(
                    "defineProperty trap result is incompatible with the existing target property",
                ));
            }
            if setting_config_false && existing.configurable {
                return Err(invariant_error(
                    "defineProperty trap reported a configurable target property as non-configurable",
                ));
            }
            if existing.configurable
                && !existing.is_accessor()
                && setting_config_false
                && descriptor.writable_field() == Some(false)
            {
                // A configurable target property cannot be reported as a
                // non-configurable, non-writable data property.
                return Err(invariant_error(
                    "defineProperty trap reported a non-configurable non-writable data property on a configurable target",
                ));
            }
            if !existing.configurable
                && !existing.is_accessor()
                && existing.writable
                && descriptor.writable_field() == Some(false)
            {
                // A non-configurable, writable data property on the target may
                // not be redefined as non-writable through the trap
                // (ECMA-262 10.5.6 [[DefineOwnProperty]]).
                return Err(invariant_error(
                    "defineProperty trap reported a non-writable redefinition of a non-configurable writable target property",
                ));
            }
        }
    }
    Ok(true)
}

/// `[[GetOwnProperty]]` for an exotic Proxy: invoke the
/// `getOwnPropertyDescriptor` trap with `(target, key)`. The trap must return
/// an object or undefined; the result is validated against the target.
pub(crate) fn proxy_get_own_property_descriptor(
    proxy: ProxyRef,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
    forward: impl FnOnce(
        Value,
        &mut crate::context::Context<'_>,
    ) -> Result<Option<Property>, RuntimeError>,
) -> Result<Option<Property>, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "getOwnPropertyDescriptor", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_get_own_property_descriptor(inner.clone(), key, env, forward);
        }
        return forward(target, env);
    };
    let result = call_function(
        trap,
        handler,
        vec![target.clone(), property_key_to_value(key)],
        env,
        false,
    )?;

    // ECMA-262 10.5.5 validates the trap's result type before observing the
    // target's own descriptor. In particular, an invalid primitive result
    // must not run an inner Proxy target's `getOwnPropertyDescriptor` trap.
    if !matches!((result).view(), crate::ValueView::Undefined) && !is_proxy_object_target(&result) {
        return Err(invariant_error(
            "getOwnPropertyDescriptor trap must return an object or undefined",
        ));
    }

    let target_descriptor =
        crate::object::observable_own_property_descriptor(target.clone(), key, env)?;

    if matches!((result).view(), crate::ValueView::Undefined) {
        // An absent target descriptor returns immediately. For a present
        // descriptor, reject non-configurable properties before consulting
        // [[IsExtensible]], preserving the specification's observable order.
        let Some(target_descriptor) = target_descriptor else {
            return Ok(None);
        };
        if !target_descriptor.configurable {
            return Err(invariant_error(
                "getOwnPropertyDescriptor trap hid a non-configurable target property",
            ));
        }
        if !crate::object::value_is_extensible(&target, env)? {
            return Err(invariant_error(
                "getOwnPropertyDescriptor trap hid a property of a non-extensible target",
            ));
        }
        return Ok(None);
    }

    // A descriptor result always observes target extensibility before
    // ToPropertyDescriptor, as required by ECMA-262 10.5.5 steps 11-12.
    let extensible_target = crate::object::value_is_extensible(&target, env)?;
    let record = crate::object::to_property_descriptor_record(result, env)?;

    // Trap returned a descriptor object: check it is compatible with the
    // target, and that a non-configurable claim is backed by the target.
    if !record.is_compatible_for_proxy_define(target_descriptor.as_ref(), extensible_target) {
        return Err(invariant_error(
            "getOwnPropertyDescriptor trap result is incompatible with the target",
        ));
    }
    if record.configurable_field() == Some(false) {
        let backed = target_descriptor
            .as_ref()
            .is_some_and(|existing| !existing.configurable);
        if !backed {
            return Err(invariant_error(
                "getOwnPropertyDescriptor trap reported a non-configurable property not backed by the target",
            ));
        }
        if record.writable_field() == Some(false) {
            let writable_backed = target_descriptor
                .as_ref()
                .is_some_and(|existing| !existing.is_accessor() && !existing.writable);
            if !writable_backed {
                return Err(invariant_error(
                    "getOwnPropertyDescriptor trap reported a non-configurable non-writable property not backed by the target",
                ));
            }
        }
    }
    Ok(Some(record.complete_for_get_own()))
}

/// `[[IsExtensible]]` for an exotic Proxy: invoke the `isExtensible` trap, then
/// enforce that the boolean result matches the target's own extensibility.
pub(crate) fn proxy_is_extensible(
    proxy: ProxyRef,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "isExtensible", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_is_extensible(inner.clone(), env);
        }
        return Ok(crate::object::ordinary_value_is_extensible(&target));
    };
    let result = call_function(trap, handler, vec![target.clone()], env, false)?;
    let trap_result = is_truthy(&result);
    // The invariant consults the target's own (proxy-aware) [[IsExtensible]].
    if trap_result != crate::object::value_is_extensible(&target, env)? {
        return Err(invariant_error(
            "isExtensible trap result disagrees with the target",
        ));
    }
    Ok(trap_result)
}

/// `[[PreventExtensions]]` for an exotic Proxy: invoke the `preventExtensions`
/// trap; a truthy result requires that the target is already non-extensible.
pub(crate) fn proxy_prevent_extensions(
    proxy: ProxyRef,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "preventExtensions", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_prevent_extensions(inner.clone(), env);
        }
        return Ok(crate::object::ordinary_prevent_extensions(&target));
    };
    let result = call_function(trap, handler, vec![target.clone()], env, false)?;
    if !is_truthy(&result) {
        return Ok(false);
    }
    // The invariant consults the target's own (proxy-aware) [[IsExtensible]].
    if crate::object::value_is_extensible(&target, env)? {
        return Err(invariant_error(
            "preventExtensions trap reported success while the target is still extensible",
        ));
    }
    Ok(true)
}

/// The ordinary `[[Prototype]]` of a value as a JavaScript value (object or
/// null), without dispatching through any Proxy trap.
fn ordinary_prototype_value(target: &Value, env: &crate::context::Context<'_>) -> Value {
    crate::value_prototype_slot(target.clone(), env)
        .map(|prototype| prototype.to_value())
        .unwrap_or(Value::null())
}

/// `[[GetPrototypeOf]]` for an exotic Proxy: invoke the `getPrototypeOf` trap.
/// The trap must return an object or null, and when the target is
/// non-extensible the result must equal the target's own prototype.
pub(crate) fn proxy_get_prototype_of(
    proxy: ProxyRef,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "getPrototypeOf", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_get_prototype_of(inner.clone(), env);
        }
        return Ok(ordinary_prototype_value(&target, env));
    };
    let result = call_function(trap, handler, vec![target.clone()], env, false)?;
    match (result).view() {
        crate::ValueView::Null => {}
        crate::ValueView::Object(object) if !crate::symbol::is_symbol_primitive(object) => {}
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => {}
        _ => {
            return Err(invariant_error(
                "getPrototypeOf trap must return an object or null",
            ));
        }
    }
    // The non-extensible invariant consults the target's own (proxy-aware)
    // [[IsExtensible]]/[[GetPrototypeOf]] so a proxy target's traps run.
    if !crate::object::value_is_extensible(&target, env)? {
        let target_prototype = target_prototype_value(&target, env)?;
        if !result.same_value(&target_prototype) {
            return Err(invariant_error(
                "getPrototypeOf trap result disagrees with a non-extensible target",
            ));
        }
    }
    Ok(result)
}

/// `[[SetPrototypeOf]]` for an exotic Proxy: invoke the `setPrototypeOf` trap.
/// A truthy result on a non-extensible target requires the requested prototype
/// to equal the target's current prototype. `prototype_value` is the requested
/// prototype as a value (an object or null).
pub(crate) fn proxy_set_prototype_of(
    proxy: ProxyRef,
    prototype_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "setPrototypeOf", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_set_prototype_of(inner.clone(), prototype_value, env);
        }
        return crate::object::ordinary_set_prototype_of(&target, prototype_value, env);
    };
    let result = call_function(
        trap,
        handler,
        vec![target.clone(), prototype_value.clone()],
        env,
        false,
    )?;
    if !is_truthy(&result) {
        return Ok(false);
    }
    // The invariant consults the target's own [[IsExtensible]]/[[GetPrototypeOf]]
    // (proxy-aware), so an abrupt completion from a proxy target propagates.
    if !crate::object::value_is_extensible(&target, env)? {
        let target_prototype = target_prototype_value(&target, env)?;
        if !prototype_value.same_value(&target_prototype) {
            return Err(invariant_error(
                "setPrototypeOf trap changed the prototype of a non-extensible target",
            ));
        }
    }
    Ok(true)
}

/// The target's [[GetPrototypeOf]] result: a Proxy target consults its trap so
/// an abrupt completion or trap-driven value participates in invariant checks.
fn target_prototype_value(
    target: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match target.view() {
        crate::ValueView::Proxy(inner) => proxy_get_prototype_of(inner.clone(), env),
        _ => Ok(ordinary_prototype_value(target, env)),
    }
}

/// `[[OwnPropertyKeys]]` for an exotic Proxy: invoke the `ownKeys` trap and
/// validate it against the target. When the trap is absent the ordinary target
/// keys (strings then symbols) are returned.
#[allow(clippy::mutable_key_type)]
pub(crate) fn proxy_own_keys(
    proxy: ProxyRef,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "ownKeys", env)? else {
        if let crate::ValueView::Proxy(inner) = target.view() {
            return proxy_own_keys(inner.clone(), env);
        }
        return Ok(ordinary_own_keys(&target));
    };
    let result = call_function(trap, handler, vec![target.clone()], env, false)?;

    // CreateListFromArrayLike, restricted to String and Symbol elements.
    let elements = create_list_from_array_like(result, env)?;
    let mut keys: Vec<PropertyKey> = Vec::with_capacity(elements.len());
    let mut seen_strings: std::collections::HashSet<crate::JsString> =
        std::collections::HashSet::with_capacity(elements.len());
    let mut seen_symbols: Vec<ObjectRef> = Vec::new();
    for element in elements {
        match element.into_owned() {
            crate::ValueOwned::String(name) => {
                if !seen_strings.insert(name.clone()) {
                    return Err(invariant_error("ownKeys trap returned duplicate keys"));
                }
                keys.push(PropertyKey::String(name));
            }
            crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
                if seen_symbols.iter().any(|seen| seen.ptr_eq(&object)) {
                    return Err(invariant_error("ownKeys trap returned duplicate keys"));
                }
                seen_symbols.push(object.clone());
                keys.push(PropertyKey::Symbol(object));
            }
            _ => {
                return Err(invariant_error(
                    "ownKeys trap result must contain only strings and symbols",
                ));
            }
        }
    }

    // Collect the target's extensibility and own keys, then split the keys by
    // configurability. These are target internal-method calls, not raw-storage
    // reads: a Proxy target must observe its own `isExtensible`, `ownKeys`, and
    // `getOwnPropertyDescriptor` traps in Proxy.[[OwnPropertyKeys]] order.
    let extensible_target = crate::object::value_is_extensible(&target, env)?;
    let target_keys = observable_own_keys(&target, env)?;
    let mut non_configurable: Vec<PropertyKey> = Vec::new();
    let mut configurable_count = 0usize;
    for key in &target_keys {
        match crate::object::observable_own_property_descriptor(target.clone(), key, env)? {
            Some(descriptor) if !descriptor.configurable => non_configurable.push(key.clone()),
            Some(_) => configurable_count += 1,
            // Proxy.[[OwnPropertyKeys]] step 16.3 classifies a key whose
            // descriptor disappeared after the target-key snapshot as
            // configurable, so it still participates in the exact-key count.
            None => configurable_count += 1,
        }
    }
    // Every non-configurable target key must be present in the trap result.
    for key in &non_configurable {
        if !keys.iter().any(|present| property_keys_equal(present, key)) {
            return Err(invariant_error(
                "ownKeys trap omitted a non-configurable target key",
            ));
        }
    }
    // A non-extensible target requires the trap result to be exactly its keys.
    if !extensible_target {
        if keys.len() != non_configurable.len() + configurable_count {
            return Err(invariant_error(
                "ownKeys trap result disagrees with a non-extensible target",
            ));
        }
        for key in &target_keys {
            if !keys.iter().any(|present| property_keys_equal(present, key)) {
                return Err(invariant_error(
                    "ownKeys trap omitted a key of a non-extensible target",
                ));
            }
        }
    }
    Ok(keys)
}

fn create_list_from_array_like(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    match value.view() {
        crate::ValueView::Array(array) => {
            let length = array.len();
            crate::array::array_like_values_from_array(array.clone(), length, env)
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => {
            let length = to_length_with_env(property_value(value.clone(), "length", env)?, env)?;
            (0..length)
                .map(|index| property_value(value.clone(), &index.to_string(), env))
                .collect()
        }
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => {
            Err(invariant_error("ownKeys trap result must be an array-like"))
        }
    }
}

/// The ordinary own keys of a value: string-keyed names followed by symbols,
/// forwarding through a Proxy to its target without dispatching traps.
fn ordinary_own_keys(target: &Value) -> Vec<PropertyKey> {
    crate::object::own_property_names(target.clone())
        .into_iter()
        .map(PropertyKey::String)
        .chain(
            crate::object::own_property_symbols(target.clone())
                .into_iter()
                .map(PropertyKey::Symbol),
        )
        .collect()
}

/// The target's observable `[[OwnPropertyKeys]]`: nested Proxies retain their
/// own trap and invariant semantics, while ordinary values use raw own keys.
fn observable_own_keys(
    target: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    match target.view() {
        crate::ValueView::Proxy(proxy) => proxy_own_keys(proxy.clone(), env),
        _ => Ok(ordinary_own_keys(target)),
    }
}

fn property_keys_equal(left: &PropertyKey, right: &PropertyKey) -> bool {
    match (left, right) {
        (PropertyKey::String(left), PropertyKey::String(right)) => left == right,
        (PropertyKey::Symbol(left), PropertyKey::Symbol(right)) => left.ptr_eq(right),
        _ => false,
    }
}

/// `[[Call]]` for an exotic Proxy: invoke the `apply` trap with
/// `(target, thisArgument, argumentsList)`, or forward to the target when the
/// trap is absent. The target must itself be callable.
pub(crate) fn proxy_apply(
    proxy: ProxyRef,
    this_value: Value,
    arguments: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "apply", env)? else {
        return crate::call_function(target, this_value, arguments, env, false);
    };
    let arguments_array = Value::array(crate::ArrayRef::new(env.realm(), arguments));
    crate::call_function(
        trap,
        handler,
        vec![target, this_value, arguments_array],
        env,
        false,
    )
}

/// `[[Construct]]` for an exotic Proxy: invoke the `construct` trap with
/// `(target, argumentsList, newTarget)`, or forward to the target when the trap
/// is absent. The trap must return an object.
pub(crate) fn proxy_construct(
    proxy: ProxyRef,
    new_target: Value,
    arguments: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    env.check_call_entry()?;
    let target = proxy.target_result()?;
    let handler = proxy.handler_result()?;
    let Some(trap) = proxy_trap(handler.clone(), "construct", env)? else {
        return crate::construct_function(target, new_target, arguments, env);
    };
    let arguments_array = Value::array(crate::ArrayRef::new(env.realm(), arguments));
    let result = crate::call_function(
        trap,
        handler,
        vec![target, arguments_array, new_target],
        env,
        false,
    )?;
    if is_proxy_object_target(&result) {
        Ok(result)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: proxy [[Construct]] must return an object".to_owned(),
        })
    }
}

/// A Proxy is callable when its target was callable at creation. Recorded at
/// ProxyCreate so the answer is stable across revocation.
pub(crate) fn proxy_is_callable(proxy: &ProxyRef) -> bool {
    proxy.inner.callable
}

/// A Proxy is a constructor when its target was a constructor at creation.
pub(crate) fn proxy_is_constructor(proxy: &ProxyRef) -> bool {
    proxy.inner.constructor
}

/// Whether `target` exposes `[[Call]]` for ProxyCreate. A proxy target reports
/// its own recorded callability (so a revoked function proxy still counts).
fn target_is_callable(target: &Value) -> bool {
    match target.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(inner) => inner.inner.callable,
        _ => false,
    }
}

/// Whether `target` exposes `[[Construct]]` for ProxyCreate.
fn target_is_constructor(target: &Value) -> bool {
    match target.view() {
        crate::ValueView::Function(function) => function.constructable,
        crate::ValueView::Proxy(inner) => inner.inner.constructor,
        _ => false,
    }
}

pub(crate) fn proxy_target_is_array_result(proxy: &ProxyRef) -> Result<bool, RuntimeError> {
    let mut current = proxy.clone();
    let mut depth = 0usize;
    loop {
        if depth >= 100_000 {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "RangeError: {}",
                    crate::stack_policy::STACK_OVERFLOW_MESSAGE
                ),
            });
        }
        match (current.target_result()?).into_owned() {
            crate::ValueOwned::Array(_) => return Ok(true),
            crate::ValueOwned::Proxy(inner) => {
                current = inner;
                depth += 1;
            }
            _ => return Ok(false),
        }
    }
}

fn revoked_proxy_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: revoked proxy".to_owned(),
    }
}

fn invariant_error(detail: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("TypeError: proxy {detail}"),
    }
}

fn proxy_trap(
    handler: Value,
    name: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    match (property_value(handler, name, env)?).into_owned() {
        crate::ValueOwned::Undefined | crate::ValueOwned::Null => Ok(None),
        crate::ValueOwned::Function(function) => Ok(Some(Value::function(function))),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: Proxy {name} trap is not callable"),
        }),
    }
}

fn ordinary_delete_property(target: Value, key: &PropertyKey) -> bool {
    match (target.into_owned(), key) {
        (crate::ValueOwned::Object(object), PropertyKey::String(key)) => {
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
                && let crate::typed_array::IndexedDelete::Handled(success) =
                    crate::typed_array::delete_indexed_element(&object, ascii)
            {
                return success;
            }
            object.delete_own_property_js(key)
        }
        (crate::ValueOwned::Object(object), PropertyKey::Symbol(symbol)) => {
            object.delete_own_symbol_property(symbol)
        }
        (crate::ValueOwned::Array(array), PropertyKey::String(key)) => {
            if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key) {
                array.delete_index(index)
            } else {
                !key.eq_str("length") && array.delete_js_property(key)
            }
        }
        (crate::ValueOwned::Array(array), PropertyKey::Symbol(symbol)) => {
            array.delete_own_symbol_property(symbol)
        }
        (crate::ValueOwned::Function(function), PropertyKey::String(key)) => {
            crate::function_delete_own_js_property(&function, key)
        }
        (crate::ValueOwned::Function(function), PropertyKey::Symbol(symbol)) => {
            crate::function_delete_own_symbol_property(&function, symbol)
        }
        (crate::ValueOwned::Map(map), key) => {
            ordinary_delete_property(Value::object(map.object()), key)
        }
        (crate::ValueOwned::Set(set), key) => {
            ordinary_delete_property(Value::object(set.object()), key)
        }
        (crate::ValueOwned::Proxy(proxy), key) => ordinary_delete_property(proxy.target(), key),
        _ => true,
    }
}

fn property_key_to_value(key: &PropertyKey) -> Value {
    match key {
        PropertyKey::String(key) => Value::string(key.clone()),
        PropertyKey::Symbol(symbol) => Value::object(symbol.clone()),
    }
}

fn is_proxy_object_target(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !crate::symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => false,
    }
}
