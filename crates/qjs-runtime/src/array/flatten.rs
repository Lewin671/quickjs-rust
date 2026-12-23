use crate::{RuntimeError, Value, property_value, to_length_with_env, to_number_with_env};

use super::{
    array_like::array_like_length,
    element_loop::{Absent, ElementCursor, ElementOrder, ElementSink, Flow, run_element_loop},
    iteration::define_directly,
    species::array_species_create,
};

const MAX_SAFE_LENGTH: usize = (1usize << 53) - 1;

pub(crate) fn native_array_prototype_flat(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.flat", env)?;
    let depth = flat_depth(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let result = array_species_create(source.receiver.clone(), 0, "flat", env)?;
    flatten_source_into_result(
        result.clone(),
        0,
        source.receiver,
        source.length,
        depth,
        env,
    )?;
    Ok(result)
}

pub(crate) fn native_array_prototype_flat_map(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.flatMap", env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "Array.prototype.flatMap callback is not callable".to_owned(),
        });
    }
    let result = array_species_create(source.receiver.clone(), 0, "flatMap", env)?;

    let callback_this = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let mut sink = FlattenResults {
        is_new_array: result
            .as_array()
            .is_some_and(|array| array.strong_count() == 1),
        result,
        next_index: 0,
    };
    run_element_loop(
        ElementCursor::new(
            &source.receiver,
            source.length,
            ElementOrder::Forward,
            Absent::Skip,
        ),
        &callback,
        &callback_this,
        &mut sink,
        env,
    )?;
    Ok(sink.result)
}

struct FlattenResults {
    result: Value,
    next_index: usize,
    /// Nothing else holds the result, so it is no element of itself and every
    /// index can be defined directly.
    is_new_array: bool,
}

impl FlattenResults {
    /// Appends `mapped`, or its elements when it is a dense array.
    #[inline(always)]
    fn append_directly(&mut self, mapped: &Value) -> bool {
        if !self.is_new_array {
            return false;
        }
        match mapped.view() {
            crate::ValueView::Array(array) => array
                .with_plain_dense_elements(|elements| {
                    for (offset, element) in elements.iter().enumerate() {
                        if define_directly(&self.result, self.next_index + offset, element.clone())
                            .is_err()
                        {
                            return false;
                        }
                    }
                    self.next_index += elements.len();
                    true
                })
                .unwrap_or(false),
            crate::ValueView::Proxy(_) => false,
            _ => {
                let stored = define_directly(&self.result, self.next_index, mapped.clone()).is_ok();
                self.next_index += usize::from(stored);
                stored
            }
        }
    }
}

impl ElementSink for FlattenResults {
    const USES_ELEMENT: bool = false;

    #[inline(always)]
    fn accept(&mut self, _index: usize, _element: &mut Value, result: Value) -> Flow {
        if self.append_directly(&result) {
            Flow::Next
        } else {
            Flow::Host(result)
        }
    }

    fn accept_in_host(
        &mut self,
        _index: usize,
        _element: &mut Value,
        result: Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        self.next_index =
            flatten_value_into_result(self.result.clone(), self.next_index, result, 1, env)?;
        Ok(())
    }
}

fn flat_depth(value: Value, env: &mut crate::context::Context<'_>) -> Result<usize, RuntimeError> {
    let number = match value.into_owned() {
        crate::ValueOwned::Undefined => return Ok(1),
        value => {
            let value = value.into_value();
            to_number_with_env(value, env)?
        }
    };

    if number.is_nan() || number <= 0.0 {
        return Ok(0);
    }
    if number.is_infinite() {
        return Ok(usize::MAX);
    }
    Ok(number.trunc() as usize)
}

fn flatten_source_into_result(
    target: Value,
    mut target_index: usize,
    receiver: Value,
    length: usize,
    depth: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    env.check_call_entry()?;
    for source_index in 0..length {
        let Some(value) =
            crate::property::get_present_index_property(&receiver, source_index, env)?
        else {
            continue;
        };
        if should_flatten(value.clone(), depth)? {
            let element_length = flattenable_length(value.clone(), env)?;
            target_index = flatten_source_into_result(
                target.clone(),
                target_index,
                value,
                element_length,
                depth.saturating_sub(1),
                env,
            )?;
        } else {
            if target_index >= MAX_SAFE_LENGTH {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: invalid array length".to_owned(),
                });
            }
            if !crate::property::create_index_data_property(
                target.clone(),
                target_index,
                value,
                env,
            )? {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Array.prototype.flat cannot create result property"
                        .to_owned(),
                });
            }
            target_index += 1;
        }
    }
    Ok(target_index)
}

fn flatten_value_into_result(
    target: Value,
    target_index: usize,
    value: Value,
    depth: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if should_flatten(value.clone(), depth)? {
        let element_length = flattenable_length(value.clone(), env)?;
        return flatten_source_into_result(
            target,
            target_index,
            value,
            element_length,
            depth.saturating_sub(1),
            env,
        );
    }

    if target_index >= MAX_SAFE_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: invalid array length".to_owned(),
        });
    }
    if !crate::property::create_index_data_property(target, target_index, value, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.prototype.flat cannot create result property".to_owned(),
        });
    }
    Ok(target_index + 1)
}

fn should_flatten(value: Value, depth: usize) -> Result<bool, RuntimeError> {
    if depth == 0 {
        return Ok(false);
    }
    super::is_array(&value)
}

fn flattenable_length(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Array(array) => Ok(array.len()),
        value => {
            let value = value.into_value();
            to_length_with_env(property_value(value, "length", env)?, env)
        }
    }
}
