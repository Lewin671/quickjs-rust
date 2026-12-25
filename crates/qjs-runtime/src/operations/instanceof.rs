use crate::{
    PropertyKey, RuntimeError, Value, call_function, error, has_property_key, is_truthy,
    property_value, symbol, to_property_key_value, value_prototype_slot,
};

/// Callback-free fast path for `left instanceof right` (`OrdinaryHasInstance`).
///
/// Soundness invariant:
/// - Returns `None` ("not handled, fall through to `eval_instanceof`"), never
///   `Some(false)`, on any bail condition.
/// - Bails (`None`) on non-functions, bound/generator/async functions, missing
///   creation realm or `Symbol.hasInstance`, any own or inherited
///   `Symbol.hasInstance` property on the RHS prototype chain, any Proxy,
///   module-namespace exotic, typed-array exotic, or non-object `.prototype`
///   on either chain walk, or any chain exceeding 64 links.
/// - Preserves ES2025 `OrdinaryHasInstance` step order: non-object `left`
///   returns `Some(false)` before reading `right.prototype`.
#[cold]
#[inline(never)]
pub(crate) fn eval_instanceof_without_env(left: &Value, right: &Value) -> Option<bool> {
    let crate::ValueView::Function(function) = right.view() else {
        return None;
    };
    if function.bound.is_some() || function.is_generator || function.is_async {
        return None;
    }
    // Fail-closed: creation realm, %Function.prototype%, and Symbol.hasInstance must resolve.
    let realm = function.realm()?;
    if !function.has_default_proto_and_no_has_instance(realm) {
        let func_proto = realm.function_prototype()?;
        let has_instance = symbol::realm_has_instance_symbol(realm)?;
        if function.own_symbol_property(&has_instance).is_some() {
            return None;
        }
        // Verify no custom Symbol.hasInstance exists on RHS's [[Prototype]] chain
        // before reaching %Function.prototype% (whose [@@hasInstance] is
        // non-writable, non-configurable OrdinaryHasInstance) or null.
        let mut proto_slot = function.effective_internal_prototype();
        let mut steps = 0usize;
        while let Some(proto) = proto_slot {
            if proto.ptr_eq(&func_proto) {
                break;
            }
            if steps >= 64 {
                return None;
            }
            steps += 1;
            match proto {
                crate::Prototype::Proxy(_) => return None,
                crate::Prototype::Object(obj) => {
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if let Some(prop) = obj.own_symbol_property(&has_instance) {
                        if !prop.is_accessor()
                            && matches!(
                                prop.value.view(),
                                crate::ValueView::Function(f)
                                    if f.native
                                        == Some(
                                            crate::function::NativeFunction::FunctionPrototypeHasInstance
                                        )
                            )
                        {
                            break;
                        }
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Map(map) => {
                    let obj = map.object();
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if obj.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Set(set) => {
                    let obj = set.object();
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if obj.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Array(array) => {
                    let arr = array.array_ref();
                    if arr.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = arr.prototype_slot();
                }
                crate::Prototype::Function(parent) => {
                    if let Some(prop) = parent.own_symbol_property(&has_instance) {
                        if !prop.is_accessor()
                            && matches!(
                                prop.value.view(),
                                crate::ValueView::Function(f)
                                    if f.native
                                        == Some(
                                            crate::function::NativeFunction::FunctionPrototypeHasInstance
                                        )
                            )
                        {
                            break;
                        }
                        return None;
                    }
                    proto_slot = parent.effective_internal_prototype();
                }
            }
        }
    }
    // OrdinaryHasInstance step 3: non-object LHS returns false before reading
    // `right.prototype` (observably skips any `.prototype` getter).
    if !crate::conversion::is_object_like(left) {
        return Some(false);
    }
    if let crate::ValueView::Object(obj) = left.view()
        && let Some(target_addr) = function.constructor_prototype_object_addr()
        && let Some(matched) = obj.has_object_prototype_in_short_chain(target_addr)
    {
        return Some(matched);
    }
    let mut current = match left.view() {
        crate::ValueView::Object(obj) => {
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Map(map) => {
            let obj = map.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Set(set) => {
            let obj = set.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Array(arr) => arr.prototype_slot(),
        crate::ValueView::Function(func) => func.effective_internal_prototype(),
        crate::ValueView::Proxy(_) => return None,
        _ => unreachable!("non-object already returned Some(false)"),
    };
    let prototype = function.constructor_prototype_data()?;
    if !crate::conversion::is_object_like(&prototype)
        || matches!(prototype.view(), crate::ValueView::Proxy(_))
        || matches!(
            prototype.view(),
            crate::ValueView::Object(obj)
                if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic()
        )
    {
        return None;
    }
    let mut steps = 0usize;
    while let Some(proto) = current {
        if steps >= 64 {
            return None;
        }
        steps += 1;
        match proto {
            crate::Prototype::Proxy(_) => return None,
            crate::Prototype::Object(obj) => {
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Object(target) if obj.ptr_eq(target))
                {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Map(map) => {
                let obj = map.object();
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Map(target) if map.ptr_eq(target)) {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Set(set) => {
                let obj = set.object();
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Set(target) if set.ptr_eq(target)) {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Array(array) => {
                let arr = array.array_ref();
                if matches!(prototype.view(), crate::ValueView::Array(target) if arr.ptr_eq(target))
                {
                    return Some(true);
                }
                current = arr.prototype_slot();
            }
            crate::Prototype::Function(func) => {
                if matches!(prototype.view(), crate::ValueView::Function(target) if func.ptr_eq(target))
                {
                    return Some(true);
                }
                current = func.effective_internal_prototype();
            }
        }
    }
    Some(false)
}

pub(super) fn eval_instanceof(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    instance_of(left, right, env).map(Value::boolean)
}

/// `InstanceofOperator`. A bound function defers to its target through the
/// whole operator, so the target's own `Symbol.hasInstance` decides; a chain of
/// bound functions is walked here instead of by recursion.
fn instance_of(
    left: Value,
    mut right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let mut unwrap_hops: u32 = 0;
    loop {
        if unwrap_hops != 0 && (unwrap_hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        if let Some(result) = custom_has_instance(&left, &right, env)? {
            return Ok(result);
        }
        let Some(target) = bound_target(&right) else {
            return unbound_has_instance(left, right, env);
        };
        right = target;
        unwrap_hops = unwrap_hops.wrapping_add(1);
    }
}

/// Calls the `Symbol.hasInstance` method of `right`. `None` means that there is
/// none, or that it is the intrinsic one, so OrdinaryHasInstance applies.
fn custom_has_instance(
    left: &Value,
    right: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<bool>, RuntimeError> {
    if matches!(
        right.view(),
        crate::ValueView::Function(function) if function.native.is_some_and(error::is_native_error)
    ) {
        return Ok(None);
    }
    let Some(symbol) = symbol::has_instance_symbol(env) else {
        return Ok(None);
    };
    // An ordinary function with no own @@hasInstance whose [[Prototype]]
    // is %Function.prototype% inherits that object's method, which is
    // non-writable and non-configurable: OrdinaryHasInstance.
    if let crate::ValueView::Function(function) = right.view()
        && function.bound.is_none()
        && !function.is_generator
        && !function.is_async
        && function.internal_prototype_slot().is_none()
        && function.own_symbol_property(&symbol).is_none()
    {
        return Ok(None);
    }
    let method = crate::property_value_key(right.clone(), &PropertyKey::Symbol(symbol), env)?;
    match method.view() {
        crate::ValueView::Undefined | crate::ValueView::Null => return Ok(None),
        // `Function.prototype[Symbol.hasInstance]` is OrdinaryHasInstance, so
        // invoking it observably does nothing the direct call does not. Skipping
        // the call keeps the whole operation off the native-call path.
        crate::ValueView::Function(function)
            if function.native
                == Some(crate::function::NativeFunction::FunctionPrototypeHasInstance) =>
        {
            return Ok(None);
        }
        _ => {}
    }
    if !crate::function::is_callable_value(&method) {
        return Err(RuntimeError::type_error(
            "Symbol.hasInstance method is not callable",
        ));
    }
    let result = call_function(method, right.clone(), vec![left.clone()], env, false)?;
    Ok(Some(is_truthy(&result)))
}

fn bound_target(value: &Value) -> Option<Value> {
    let bound = value.as_function()?.bound.as_ref()?;
    Some(bound.target.clone())
}

pub(crate) fn ordinary_has_instance(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match bound_target(&right) {
        Some(target) => instance_of(left, target, env),
        None => unbound_has_instance(left, right, env),
    }
}

/// OrdinaryHasInstance for a constructor that is not a bound function.
fn unbound_has_instance(
    left: Value,
    constructor: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if !crate::function::is_callable_value(&constructor) {
        return Err(RuntimeError::msg(
            "right-hand side of instanceof is not callable",
        ));
    }
    // OrdinaryHasInstance step 3: a non-object operand is never an instance
    // (checked before reading the constructor's `prototype`).
    if !crate::conversion::is_object_like(&left) {
        return Ok(false);
    }
    let prototype = property_value(constructor, "prototype", env)?;
    if !crate::conversion::is_object_like(&prototype) {
        return Err(RuntimeError::msg("function prototype is not an object"));
    }
    // Walk the operand's [[GetPrototypeOf]] chain so a Proxy's getPrototypeOf
    // trap participates (and its invariant checks can throw), instead of a
    // structural walk over the raw prototype slots.
    let mut current = left;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        match (value_get_prototype_of(current, env)?).into_owned() {
            crate::ValueOwned::Null => return Ok(false),
            proto => {
                let proto = proto.into_value();
                if proto.same_value(&prototype) {
                    return Ok(true);
                }
                current = proto;
                hops = hops.wrapping_add(1);
            }
        }
    }
}

/// A value's `[[GetPrototypeOf]]` as a JavaScript value (object or null),
/// dispatching a Proxy's `getPrototypeOf` trap.
fn value_get_prototype_of(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_get_prototype_of(proxy, env),
        other => {
            let other = other.into_value();
            Ok(value_prototype_slot(other, env)
                .map(|prototype| prototype.to_value())
                .unwrap_or(Value::null()))
        }
    }
}

pub(super) fn eval_in(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // `in` requires an object right operand (checked before HasProperty), and
    // must propagate an abrupt completion from a Proxy `has` trap verbatim
    // rather than masking it as a "not an object" error.
    if !matches!(
        right.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
    ) {
        return Err(RuntimeError::type_error(
            "right operand of in is not an object",
        ));
    }
    let key = to_property_key_value(left, env)?;
    has_property_key(right, env, &key).map(Value::boolean)
}
