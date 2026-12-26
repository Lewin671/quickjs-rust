use std::collections::HashMap;

use crate::{ArrayRef, Function, NativeFunction, ObjectRef, RuntimeError, Value};

use super::{
    all::{arg0, identity_entry, new_element_function, reserve_element, settle_combinator_element},
    capability::{self, PromiseCapability},
    perform::{self, ElementHandler},
};

/// `Promise.any` (ES2023 27.2.4.3): fulfils with the first input to fulfil, or
/// rejects with an `AggregateError` collecting every rejection reason.
pub(crate) fn native_promise_any(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let aggregate_error = function
        .native_captures()
        .promise_prototypes()
        .and_then(|captures| captures.aggregate_error.clone());
    let mut handler = AnyHandler {
        errors: ArrayRef::new(env.realm(), Vec::new()),
        remaining: perform::new_remaining(1, env.realm().atoms()),
        aggregate_error,
    };
    perform::run_combinator(
        this_value,
        arg0(argument_values),
        "Promise.any",
        &mut handler,
        env,
    )
}

struct AnyHandler {
    errors: ArrayRef,
    remaining: ObjectRef,
    aggregate_error: Option<Value>,
}

impl ElementHandler for AnyHandler {
    fn on_element(
        &mut self,
        index: usize,
        capability: &PromiseCapability,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(Value, Value), RuntimeError> {
        reserve_element(&self.errors, &self.remaining, index);

        let already_called = ObjectRef::new(HashMap::new(), env.realm().atoms());
        let on_rejected = new_element_function(
            env.realm(),
            NativeFunction::PromiseAnyRejectElement,
            index,
            &self.errors,
            &self.remaining,
            &already_called,
            &capability.reject,
            self.aggregate_error.clone(),
        );

        // onFulfilled is the capability's resolve: the first fulfilment wins.
        Ok((capability.resolve.clone(), Value::function(on_rejected)))
    }

    fn on_complete(
        &mut self,
        _count: usize,
        capability: &PromiseCapability,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        if perform::decrement_remaining(&self.remaining) == 0.0 {
            let error = build_aggregate_error(&self.errors, self.aggregate_error.clone(), env);
            capability::capability_reject(capability, error, env)?;
        }
        Ok(())
    }
}

/// Promise.any Reject Element function (ES2023 27.2.4.3.3): records a rejection
/// reason and, once every element has rejected, rejects the result capability
/// with an `AggregateError`. Guarded so it runs at most once.
pub(crate) fn native_promise_any_reject_element(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    settle_combinator_element(
        function,
        "Promise.any",
        argument_values,
        env,
        identity_entry,
        build_aggregate_error,
    )
}

fn build_aggregate_error(
    errors: &ArrayRef,
    constructor: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Value {
    let errors_value = Value::array(errors.clone());
    let message = Value::string("All promises were rejected".to_owned().into());
    let constructor = constructor.or_else(|| {
        env.realm()
            .error_constructor(crate::context::ErrorKind::AggregateError)
            .map(Value::function)
    });
    if let Some(constructor) = constructor
        && let Ok(value) = crate::construct_function(
            constructor.clone(),
            constructor,
            vec![errors_value.clone(), message.clone()],
            env,
        )
    {
        return value;
    }

    let object = ObjectRef::new_ordered(
        vec![
            (
                "name".to_owned(),
                Value::string("AggregateError".to_owned().into()),
            ),
            ("message".to_owned(), message),
            ("errors".to_owned(), errors_value),
        ],
        env.realm().atoms(),
    );
    Value::object(object)
}
