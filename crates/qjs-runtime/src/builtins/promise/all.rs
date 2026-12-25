use std::collections::HashMap;

use crate::function::{NativeCaptures, PromiseElementCaptures};
use crate::{ArrayRef, Function, NativeFunction, ObjectRef, RuntimeError, Value, call_function};

use super::{
    capability::PromiseCapability,
    perform::{self, ElementHandler},
};

/// `Promise.all` (ES2023 27.2.4.1): resolves with an array of every fulfilled
/// value once all input promises fulfil, or rejects with the first rejection.
pub(crate) fn native_promise_all(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let handler = AllHandler {
        values: ArrayRef::new(env.realm(), Vec::new()),
        remaining: perform::new_remaining(1, env.realm().atoms()),
    };
    perform::run_combinator(
        this_value,
        arg0(argument_values),
        "Promise.all",
        handler,
        env,
    )
}

struct AllHandler {
    values: ArrayRef,
    remaining: ObjectRef,
}

impl ElementHandler for AllHandler {
    fn on_element(
        &mut self,
        index: usize,
        capability: &PromiseCapability,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(Value, Value), RuntimeError> {
        reserve_element(&self.values, &self.remaining, index);
        let already_called = ObjectRef::new(HashMap::new(), env.realm().atoms());
        let on_fulfilled = new_element_function(
            env.realm(),
            NativeFunction::PromiseAllResolveElement,
            index,
            &self.values,
            &self.remaining,
            &already_called,
            &capability.resolve,
            None,
        );
        Ok((Value::function(on_fulfilled), capability.reject.clone()))
    }

    fn on_complete(
        &mut self,
        _count: usize,
        capability: &PromiseCapability,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        if perform::decrement_remaining(&self.remaining) == 0.0 {
            super::capability::capability_resolve(
                capability,
                Value::array(self.values.clone()),
                env,
            )?;
        }
        Ok(())
    }
}

/// Promise.all Resolve Element function (ES2023 27.2.4.1.3): records the
/// fulfilled value at its index and, when the last outstanding element settles,
/// resolves the result capability with the values array. Guarded so it runs at
/// most once.
pub(crate) fn native_promise_all_resolve_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    settle_combinator_element(
        function,
        "Promise.all",
        argument_values,
        env,
        identity_entry,
        array_result,
    )
}

pub(super) fn arg0(argument_values: &[Value]) -> Value {
    argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
}

pub(super) fn reserve_element(values: &ArrayRef, remaining: &ObjectRef, index: usize) {
    let _ = values.set(index, Value::undefined());
    perform::increment_remaining(remaining);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn new_element_function(
    realm: &crate::function::Realm,
    native: NativeFunction,
    index: usize,
    values: &ArrayRef,
    remaining: &ObjectRef,
    already_called: &ObjectRef,
    settle: &Value,
    aggregate_error: Option<Value>,
) -> Function {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::PromiseElement(PromiseElementCaptures {
        index,
        values: values.clone(),
        remaining: remaining.clone(),
        already_called: already_called.clone(),
        settle: settle.clone(),
        aggregate_error,
    }));
    function
}

pub(super) fn identity_entry(value: Value, _env: &mut crate::context::Context<'_>) -> Value {
    value
}

pub(super) fn array_result(
    values: &ArrayRef,
    _aggregate_error: Option<Value>,
    _env: &mut crate::context::Context<'_>,
) -> Value {
    Value::array(values.clone())
}

/// Non-generic shared settlement core for `Promise.all`, `Promise.allSettled`,
/// and `Promise.any` element reaction functions.
pub(super) fn settle_combinator_element(
    function: &Function,
    label: &str,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    make_entry: fn(Value, &mut crate::context::Context<'_>) -> Value,
    build_final: fn(&ArrayRef, Option<Value>, &mut crate::context::Context<'_>) -> Value,
) -> Result<Value, RuntimeError> {
    if already_called(function) {
        return Ok(Value::undefined());
    }
    let captures = function
        .native_captures()
        .promise_element()
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: format!("{label} element is missing its capture payload"),
        })?;
    let index = captures.index;
    let values = captures.values.clone();
    let remaining = captures.remaining.clone();
    let settle = captures.settle.clone();
    let aggregate_error = captures.aggregate_error.clone();

    let entry = make_entry(arg0(argument_values), env);
    let _ = values.set(index, entry);
    if perform::decrement_remaining(&remaining) == 0.0 {
        let final_value = build_final(&values, aggregate_error, env);
        call_function(settle, Value::undefined(), vec![final_value], env, false)?;
    }
    Ok(Value::undefined())
}

/// Reads-and-sets the single-call guard, returning whether it was already set.
pub(super) fn already_called(function: &Function) -> bool {
    let Some(captures) = function.native_captures().promise_element() else {
        return false;
    };
    let cell = &captures.already_called;
    if cell.own_property("called").is_some() {
        return true;
    }
    cell.define_non_enumerable("called".to_owned(), Value::boolean(true));
    false
}
