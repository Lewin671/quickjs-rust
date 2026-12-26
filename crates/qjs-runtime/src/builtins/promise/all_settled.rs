use std::collections::HashMap;

use crate::{ArrayRef, Function, NativeFunction, ObjectRef, Property, RuntimeError, Value};

use super::{
    PROMISE_FULFILLED, PROMISE_REJECTED,
    all::{arg0, array_result, new_element_function, reserve_element, settle_combinator_element},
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
    let mut handler = AllSettledHandler {
        values: ArrayRef::new(env.realm(), Vec::new()),
        remaining: perform::new_remaining(1, env.realm().atoms()),
    };
    perform::run_combinator(
        this_value,
        arg0(argument_values),
        "Promise.allSettled",
        &mut handler,
        env,
    )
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
        env: &mut crate::context::Context<'_>,
    ) -> Result<(Value, Value), RuntimeError> {
        reserve_element(&self.values, &self.remaining, index);

        // A single alreadyCalled record is shared by the resolve and reject
        // element functions for this index, so only the first observed
        // settlement is recorded.
        let already_called = ObjectRef::new(HashMap::new(), env.realm().atoms());
        let on_fulfilled = new_element_function(
            env.realm(),
            NativeFunction::PromiseAllSettledResolveElement,
            index,
            &self.values,
            &self.remaining,
            &already_called,
            &capability.resolve,
            None,
        );
        let on_rejected = new_element_function(
            env.realm(),
            NativeFunction::PromiseAllSettledRejectElement,
            index,
            &self.values,
            &self.remaining,
            &already_called,
            &capability.resolve,
            None,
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
    settle_combinator_element(
        function,
        "Promise.allSettled",
        argument_values,
        env,
        fulfilled_result_object,
        array_result,
    )
}

pub(crate) fn native_promise_all_settled_reject_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    settle_combinator_element(
        function,
        "Promise.allSettled",
        argument_values,
        env,
        rejected_result_object,
        array_result,
    )
}

fn fulfilled_result_object(value: Value, env: &mut crate::context::Context<'_>) -> Value {
    settled_result_object(PROMISE_FULFILLED, value, env)
}

fn rejected_result_object(reason: Value, env: &mut crate::context::Context<'_>) -> Value {
    settled_result_object(PROMISE_REJECTED, reason, env)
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
    let key = if state == PROMISE_FULFILLED {
        "value"
    } else {
        "reason"
    };
    object.define_property(key.to_owned(), Property::data(value, true, true, true));
    Value::object(object)
}
