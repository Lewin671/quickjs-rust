//! Operator evaluation for the interpreter: binary, unary, `ToNumeric` and
//! update operators, the `for`-`in` key helpers, and the string and
//! equality fast paths, which answer without running user code or decline.

use num_bigint::BigInt;
use qjs_ast::{BinaryOp, UnaryOp, UpdateOp};

use crate::{
    ArrayRef, JsString, PreferredType, RuntimeError, Value, error, is_truthy, operations,
    to_number_with_env, to_primitive_with_hint, value::JsStringBuilder,
};

use crate::bytecode::vm_props::{
    enumerable_keys, enumerable_keys_ordinary_fast, fast_number_binary, fast_number_unary,
};
use crate::bytecode::{enumerate_keys_cache::EnumerateKeysCache, vm::Vm};

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn eval_binary_values(
        &mut self,
        left: Value,
        op: BinaryOp,
        right: Value,
    ) -> Result<Value, RuntimeError> {
        self.eval_binary_values_with_fused_target(left, op, right, None)
    }

    pub(in crate::bytecode) fn eval_binary_values_with_fused_target(
        &mut self,
        left: Value,
        op: BinaryOp,
        right: Value,
        fused_assign_slot: Option<usize>,
    ) -> Result<Value, RuntimeError> {
        if let Some(value) = fast_number_binary(&left, op, &right) {
            return Ok(value);
        }
        let (left, right) = if op == BinaryOp::Add {
            match (left.into_owned(), right) {
                (crate::ValueOwned::String(left), right)
                    if crate::bytecode::vm_string_append::is_appendable(&right) =>
                {
                    if let Some(slot) = fused_assign_slot {
                        self.prepare_fused_local_string_reuse(slot, &left);
                    } else {
                        self.prepare_compound_string_reuse(&left);
                    }
                    match crate::bytecode::vm_string_append::concat_primitives(
                        Value::string(left),
                        right,
                    ) {
                        Ok(value) => return Ok(value),
                        Err(operands) => operands,
                    }
                }
                (left, right) => (left.into_value(), right),
            }
        } else {
            (left, right)
        };
        if let Some(value) = operations::eval_binary_without_env(&left, op, &right) {
            return Ok(value);
        }
        if let Some(value) = fast_primitive_string_binary(&left, op, &right) {
            return Ok(value);
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
            && is_object_like(&left)
            && is_object_like(&right)
        {
            let equal = fast_reference_eq(&left, &right);
            return Ok(Value::boolean(if op == BinaryOp::Eq {
                equal
            } else {
                !equal
            }));
        }
        if matches!(op, BinaryOp::StrictEq | BinaryOp::StrictNe)
            && let Some(equal) = fast_strict_eq(&left, &right)
        {
            return Ok(Value::boolean(if op == BinaryOp::StrictEq {
                equal
            } else {
                !equal
            }));
        }
        self.eval_binary_with_realm(left, op, right)
    }

    #[inline(never)]
    fn eval_binary_with_realm(
        &mut self,
        left: Value,
        op: BinaryOp,
        right: Value,
    ) -> Result<Value, RuntimeError> {
        if !matches!(op, BinaryOp::In | BinaryOp::Instanceof)
            && is_non_reentrant_primitive(&left)
            && is_non_reentrant_primitive(&right)
        {
            let mut env = self.context();
            return operations::eval_binary(left, op, right, &mut env);
        }
        self.with_context(|env| {
            if op == BinaryOp::Instanceof
                && matches!(
                    (right).view(),
                    crate::ValueView::Function(function) if function.native.is_some_and(error::is_native_error)
                )
            {
                return operations::ordinary_has_instance(left, right, env).map(Value::boolean);
            }
            operations::eval_binary(left, op, right, env)
        })
    }

    pub(in crate::bytecode) fn eval_unary_value(
        &mut self,
        op: UnaryOp,
        value: Value,
    ) -> Result<Value, RuntimeError> {
        match op {
            UnaryOp::Not => return Ok(Value::boolean(!is_truthy(&value))),
            UnaryOp::Void => return Ok(Value::undefined()),
            _ => {}
        }
        if let Some(value) = fast_number_unary(op, &value) {
            return Ok(value);
        }
        if is_non_reentrant_primitive(&value) {
            let mut env = self.context();
            return operations::eval_unary(op, value, &mut env);
        }
        self.with_context(|env| operations::eval_unary(op, value, env))
    }

    pub(in crate::bytecode) fn eval_to_numeric_value(
        &mut self,
        value: Value,
    ) -> Result<Value, RuntimeError> {
        if matches!(
            value.view(),
            crate::ValueView::Number(_) | crate::ValueView::BigInt(_)
        ) {
            return Ok(value);
        }
        if is_non_reentrant_primitive(&value) {
            let mut env = self.context();
            return Ok(Value::number(to_number_with_env(value, &mut env)?));
        }
        self.with_context(|env| {
            let primitive = to_primitive_with_hint(value, PreferredType::Number, env)?;
            let result = match primitive.into_owned() {
                crate::ValueOwned::BigInt(b) => Value::bigint_ref(b),
                value => {
                    let value = value.into_value();
                    Value::number(to_number_with_env(value, env)?)
                }
            };
            Ok(result)
        })
    }

    pub(in crate::bytecode) fn eval_update_value(
        &mut self,
        op: UpdateOp,
        value: Value,
    ) -> Result<Value, RuntimeError> {
        let value = match value.into_owned() {
            crate::ValueOwned::Number(number) => {
                return Ok(match op {
                    UpdateOp::Increment => Value::number(number + 1.0),
                    UpdateOp::Decrement => Value::number(number - 1.0),
                });
            }
            crate::ValueOwned::BigInt(value) => {
                let value = value.unwrap_or_clone();
                let one = BigInt::from(1);
                return Ok(match op {
                    UpdateOp::Increment => Value::bigint(value + one),
                    UpdateOp::Decrement => Value::bigint(value - one),
                });
            }
            value => value.into_value(),
        };
        if is_non_reentrant_primitive(&value) {
            let mut env = self.context();
            let number = to_number_with_env(value, &mut env)?;
            return Ok(match op {
                UpdateOp::Increment => Value::number(number + 1.0),
                UpdateOp::Decrement => Value::number(number - 1.0),
            });
        }
        self.with_context(|env| {
            let primitive = to_primitive_with_hint(value, PreferredType::Number, env)?;
            let result = match primitive.into_owned() {
                crate::ValueOwned::BigInt(value) => {
                    let value = value.unwrap_or_clone();
                    let one = BigInt::from(1);
                    match op {
                        UpdateOp::Increment => Value::bigint(value + one),
                        UpdateOp::Decrement => Value::bigint(value - one),
                    }
                }
                value => {
                    let value = value.into_value();
                    let number = to_number_with_env(value, env)?;
                    match op {
                        UpdateOp::Increment => Value::number(number + 1.0),
                        UpdateOp::Decrement => Value::number(number - 1.0),
                    }
                }
            };
            Ok(result)
        })
    }

    pub(in crate::bytecode) fn enumerate_keys(
        &mut self,
        dst: u16,
        src: u16,
        cache: &EnumerateKeysCache,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let keys = if let Some(keys) = enumerate_keys_from_cache(&value, cache) {
            keys
        } else if let Some(values) = enumerable_keys_ordinary_fast(&value) {
            let keys = ArrayRef::new(self.realm(), values);
            cache.record(&value, keys.clone());
            keys
        } else {
            self.with_context(|env| enumerate_keys_cached(&value, cache, env))?
        };
        self.write_reg(dst, Value::array(keys));
        Ok(())
    }

    pub(in crate::bytecode) fn for_in_key_is_enumerable(
        &mut self,
        dst: u16,
        target_reg: u16,
        key_reg: u16,
    ) -> Result<(), RuntimeError> {
        let key = self.take_reg(key_reg);
        let target = self.take_reg(target_reg);
        let Some(key) = key.as_js_string() else {
            return Err(RuntimeError {
                thrown: None,
                message: "for-in key must be a string".to_owned(),
            });
        };
        let enumerable = match for_in_ordinary_property_is_enumerable(&target, key) {
            Some(enumerable) => enumerable,
            None => self.with_context(|env| for_in_property_is_enumerable(target, key, env))?,
        };
        self.write_reg(dst, Value::boolean(enumerable));
        Ok(())
    }
}

/// Returns `true` for primitive values whose coercion/arithmetic can never
/// invoke JS (`ToPrimitive`, getters, or Proxy traps).
#[inline(always)]
pub(in crate::bytecode) fn is_non_reentrant_primitive(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Undefined
            | crate::ValueView::Null
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Number(_)
            | crate::ValueView::String(_)
            | crate::ValueView::BigInt(_)
    )
}

/// The keys a `for-in` over `value` visits, from the site's cache when every
/// object on the chain is unchanged since the last enumeration there.
pub(in crate::bytecode) fn enumerate_keys_cached(
    value: &Value,
    cache: &EnumerateKeysCache,
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayRef, RuntimeError> {
    if let Some(keys) = enumerate_keys_from_cache(value, cache) {
        return Ok(keys);
    }
    let values = enumerable_keys(value.clone(), env)?;
    let keys = ArrayRef::new(env.realm(), values);
    cache.record(value, keys.clone());
    Ok(keys)
}

/// `enumerate_keys_cached` where the site's cache answers, which needs no
/// environment.
pub(in crate::bytecode) fn enumerate_keys_from_cache(
    value: &Value,
    cache: &EnumerateKeysCache,
) -> Option<ArrayRef> {
    cache.get(value)
}

/// `for_in_property_is_enumerable` for an object whose chain, up to the
/// holder of `key` or its end, is ordinary: answered from storage without an
/// environment. `None` at the first exotic or promoted-global layer.
#[inline(always)]
pub(in crate::bytecode) fn for_in_ordinary_property_is_enumerable(
    target: &Value,
    key: &JsString,
) -> Option<bool> {
    let object = target.as_object()?;
    if object.blocks_inline_object_props() || object.is_module_namespace_exotic() {
        return None;
    }
    if let Some(enumerable) = object.own_property_enumerable_js(key) {
        return Some(enumerable);
    }
    for_in_ordinary_prototype_is_enumerable_cold(object, key)
}

#[cold]
#[inline(never)]
fn for_in_ordinary_prototype_is_enumerable_cold(
    object: &crate::ObjectRef,
    key: &JsString,
) -> Option<bool> {
    let mut current = match object.prototype_slot() {
        None => return Some(false),
        Some(crate::value::Prototype::Object(prototype)) => prototype,
        Some(_) => return None,
    };
    loop {
        if current.blocks_inline_object_props() || current.is_module_namespace_exotic() {
            return None;
        }
        if let Some(enumerable) = current.own_property_enumerable_js(key) {
            return Some(enumerable);
        }
        match current.prototype_slot() {
            None => return Some(false),
            Some(crate::value::Prototype::Object(prototype)) => current = prototype,
            Some(_) => return None,
        }
    }
}

/// Walks `target`'s live `[[Prototype]]` chain looking for an own descriptor
/// of `key`, dispatching each Proxy's `[[GetOwnProperty]]` and
/// `[[GetPrototypeOf]]` traps. A structural descriptor lookup is not
/// sufficient here: an ordinary object can reach a Proxy through a live
/// array or function prototype, and the key must be re-checked through that
/// Proxy before the loop body observes it.
pub(in crate::bytecode) fn for_in_property_is_enumerable(
    target: Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    // Ordinary objects answer from their own storage: no owned key, no
    // descriptor clone, no environment. `for (c in table)` inside a hot
    // loop re-checks every key once per iteration, and this used to be
    // the loop's largest single cost. The walk drops to the observable
    // path at the first exotic holder -- a Proxy, a typed array, a module
    // namespace, an array or function prototype -- so nothing a trap or
    // an exotic [[GetOwnProperty]] could observe is skipped.
    // A primitive target was enumerated through its wrapper (ToObject), so
    // its keys are rechecked there too, inherited ones included.
    let target = match target.into_owned() {
        other @ (crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)) => {
            crate::object::boxed_primitive(other.into_value(), env).unwrap_or(Value::null())
        }
        target => target.into_value(),
    };
    let mut current = target;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if !object.is_module_namespace_exotic() && !object.is_typed_array_exotic() =>
            {
                if let Some(enumerable) = object.own_property_enumerable_js(key) {
                    return Ok(enumerable);
                }
                match object.prototype_slot() {
                    None => return Ok(false),
                    Some(crate::value::Prototype::Object(prototype)) => {
                        current = Value::object(prototype);
                        hops = hops.wrapping_add(1);
                    }
                    Some(prototype) => {
                        current = prototype.to_value();
                        break;
                    }
                }
            }
            crate::ValueOwned::Null | crate::ValueOwned::Undefined => return Ok(false),
            other => {
                let other = other.into_value();
                current = other;
                break;
            }
        }
    }
    let property_key = crate::PropertyKey::String(key.clone());
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        if current.is_nullish() {
            return Ok(false);
        }
        if let Some(property) =
            crate::object::observable_own_property_descriptor(current.clone(), &property_key, env)?
        {
            return Ok(property.enumerable);
        }
        current = match current.into_owned() {
            crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_get_prototype_of(proxy, env)?,
            value => {
                let value = value.into_value();
                crate::value_prototype_slot(value, env)
                    .map(|prototype| prototype.to_value())
                    .unwrap_or(Value::null())
            }
        };
        hops = hops.wrapping_add(1);
    }
}

fn fast_primitive_string_binary(left: &Value, op: BinaryOp, right: &Value) -> Option<Value> {
    if let (crate::ValueView::String(left), crate::ValueView::String(right)) =
        (left.view(), right.view())
    {
        let value = match op {
            BinaryOp::Eq | BinaryOp::StrictEq => Value::boolean(left == right),
            BinaryOp::Ne | BinaryOp::StrictNe => Value::boolean(left != right),
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let ordering = left.cmp(right);
                Value::boolean(match op {
                    BinaryOp::Lt => ordering.is_lt(),
                    BinaryOp::Le => ordering.is_le(),
                    BinaryOp::Gt => ordering.is_gt(),
                    BinaryOp::Ge => ordering.is_ge(),
                    _ => unreachable!("relational operator matched above"),
                })
            }
            BinaryOp::Add => {
                let mut result = JsStringBuilder::with_capacity(
                    left.len_units().checked_add(right.len_units())?,
                );
                result.push_js_string(left);
                result.push_js_string(right);
                Value::string(result.finish())
            }
            _ => return None,
        };
        return Some(value);
    }
    if op != BinaryOp::Add || (!left.is_string() && !right.is_string()) {
        return None;
    }
    // Both operands are written straight into the result, rather than each
    // into a string of its own first.
    if !crate::bytecode::vm_string_append::is_appendable(left)
        || !crate::bytecode::vm_string_append::is_appendable(right)
    {
        return None;
    }
    let estimate = |value: &Value| match value.view() {
        crate::ValueView::String(text) => text.len_units(),
        _ => 24,
    };
    let mut result = JsStringBuilder::with_capacity(estimate(left).checked_add(estimate(right))?);
    crate::bytecode::vm_string_append::push_primitive(&mut result, left);
    crate::bytecode::vm_string_append::push_primitive(&mut result, right);
    Some(Value::string(result.finish()))
}

pub(in crate::bytecode) fn fast_strict_eq(left: &Value, right: &Value) -> Option<bool> {
    match (left.view(), right.view()) {
        (crate::ValueView::String(left), crate::ValueView::String(right)) => Some(left == right),
        (crate::ValueView::Boolean(left), crate::ValueView::Boolean(right)) => Some(left == right),
        (crate::ValueView::Null, crate::ValueView::Null)
        | (crate::ValueView::Undefined, crate::ValueView::Undefined) => Some(true),
        (crate::ValueView::BigInt(left), crate::ValueView::BigInt(right)) => Some(left == right),
        (crate::ValueView::Number(_), crate::ValueView::Number(_)) => None,
        // Strict equality on the object-like variants is reference identity,
        // and an object is never strictly equal to a primitive. Answering both
        // here keeps `a === b` off the realm-building slow path, which used to
        // cost an order of magnitude more than the comparison itself.
        (crate::ValueView::Array(_), _)
        | (crate::ValueView::Function(_), _)
        | (crate::ValueView::Map(_), _)
        | (crate::ValueView::Set(_), _)
        | (crate::ValueView::Object(_), _)
        | (crate::ValueView::Proxy(_), _)
        | (_, crate::ValueView::Array(_))
        | (_, crate::ValueView::Function(_))
        | (_, crate::ValueView::Map(_))
        | (_, crate::ValueView::Set(_))
        | (_, crate::ValueView::Object(_))
        | (_, crate::ValueView::Proxy(_)) => Some(fast_reference_eq(left, right)),
        _ => Some(false),
    }
}

/// Whether `value` is an ordinary object-like value, i.e. one whose loose
/// equality against another such value is reference identity. A symbol
/// primitive is stored as an object but has its own language type, so
/// `symbol == object` still coerces the object side and is excluded here.
pub(in crate::bytecode) fn is_object_like(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !crate::symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_) => true,
        crate::ValueView::Proxy(_) => false,
        _ => false,
    }
}

/// Reference identity for two object-like values. Values of different variants
/// are distinct objects, and an object-like value is never identical to a
/// primitive.
pub(in crate::bytecode) fn fast_reference_eq(left: &Value, right: &Value) -> bool {
    match (left.view(), right.view()) {
        (crate::ValueView::Object(left), crate::ValueView::Object(right)) => left.ptr_eq(right),
        (crate::ValueView::Array(left), crate::ValueView::Array(right)) => left.ptr_eq(right),
        (crate::ValueView::Function(left), crate::ValueView::Function(right)) => left == right,
        (crate::ValueView::Map(left), crate::ValueView::Map(right)) => left.ptr_eq(right),
        (crate::ValueView::Set(left), crate::ValueView::Set(right)) => left.ptr_eq(right),
        (crate::ValueView::Proxy(left), crate::ValueView::Proxy(right)) => left.ptr_eq(right),
        _ => false,
    }
}
