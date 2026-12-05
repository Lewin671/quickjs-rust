use crate::function::NativeCaptures;
use crate::function::PromiseElementCaptures;
use std::collections::HashMap;

use crate::{
    ArrayRef, Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, call_function,
};

use super::{
    PROMISE_FULFILLED, PROMISE_REJECTED,
    all::already_called,
    capability::PromiseCapability,
    perform::{self, ElementHandler},
};

/// `Promise.allSettled` (ES2023 27.2.4.2): always fulfils, with an array of
/// `{ status, value }` / `{ status, reason }` records once every input settles.
pub(crate) fn native_promise_all_settled(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iterable = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let handler = AllSettledHandler {
        values: ArrayRef::new(env.realm(), Vec::new()),
        remaining: perform::new_remaining(1, env.realm().atoms()),
    };
    perform::run_combinator(this_value, iterable, "Promise.allSettled", handler, env)
}

struct AllSettledHandler {
    values: ArrayRef,
    remaining: ObjectRef,
}

impl ElementHandler for AllSettledHandler {
    fn on_element(
        &mut self,
        index: usize,
        capability: &PromiseCapability,
        _env: &mut crate::context::Context<'_>,
    ) -> Result<(Value, Value), RuntimeError> {
        let _ = self.values.set(index, Value::undefined());
        perform::increment_remaining(&self.remaining);

        // A single alreadyCalled record is shared by the resolve and reject
        // element functions for this index, so only the first observed
        // settlement is recorded.
        let already_called = ObjectRef::new(HashMap::new(), _env.realm().atoms());
        let on_fulfilled = element_function(
            _env.realm(),
            NativeFunction::PromiseAllSettledResolveElement,
            index,
            &self.values,
            &self.remaining,
            &already_called,
            capability,
        );
        let on_rejected = element_function(
            _env.realm(),
            NativeFunction::PromiseAllSettledRejectElement,
            index,
            &self.values,
            &self.remaining,
            &already_called,
            capability,
        );
        Ok((Value::function(on_fulfilled), Value::function(on_rejected)))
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

pub(crate) fn native_promise_all_settled_resolve_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    settle_element(function, argument_values, env, PROMISE_FULFILLED)
}

pub(crate) fn native_promise_all_settled_reject_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    settle_element(function, argument_values, env, PROMISE_REJECTED)
}

fn element_function(
    realm: &crate::function::Realm,
    native: NativeFunction,
    index: usize,
    values: &ArrayRef,
    remaining: &ObjectRef,
    already_called: &ObjectRef,
    capability: &PromiseCapability,
) -> Function {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::PromiseElement(PromiseElementCaptures {
        index,
        values: values.clone(),
        remaining: remaining.clone(),
        already_called: already_called.clone(),
        settle: capability.resolve.clone(),
        aggregate_error: None,
    }));
    function
}

fn settle_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    state: &str,
) -> Result<Value, RuntimeError> {
    if already_called(function) {
        return Ok(Value::undefined());
    }
    let captures = function
        .native_captures()
        .promise_element()
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "Promise.allSettled element is missing its capture payload".into(),
        })?;
    let index = captures.index;
    let values = captures.values.clone();
    let remaining = captures.remaining.clone();

    let settled_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let _ = values.set(index, settled_result_object(state, settled_value, env));
    if perform::decrement_remaining(&remaining) == 0.0 {
        let resolve = captures.settle.clone();
        call_function(
            resolve,
            Value::undefined(),
            vec![Value::array(values)],
            env,
            false,
        )?;
    }
    Ok(Value::undefined())
}

/// Builds an ordinary object `{ status, value }` or `{ status, reason }` with
/// the spec property order, `%Object.prototype%`, and default data attributes
/// (writable, enumerable, configurable).
fn settled_result_object(state: &str, value: Value, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        crate::object_prototype(env),
        env.realm().atoms(),
    );
    object.define_property(
        "status".to_owned(),
        Property::data(Value::string(state.to_owned().into()), true, true, true),
    );
    let (key, value_key) = if state == PROMISE_FULFILLED {
        ("value", value)
    } else {
        ("reason", value)
    };
    object.define_property(key.to_owned(), Property::data(value_key, true, true, true));
    Value::object(object)
}
