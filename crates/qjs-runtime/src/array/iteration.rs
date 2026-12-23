use super::{
    array_like::array_like_length,
    element_loop::{
        Absent, ElementCursor, ElementOrder, ElementSink, Flow, IgnoreResults, Search,
        run_element_loop, run_reduction,
    },
    species::{
        array_species_create, create_index_data_property_or_throw,
        validate_array_species_constructor,
    },
};
use crate::{RuntimeError, Value, array_prototype, is_truthy};

const MAX_ARRAY_LENGTH: usize = u32::MAX as usize;
const DYNAMIC_MAP_INDEX_LIMIT: usize = 100_000;

struct MethodSpec {
    name: &'static str,
    full_name: &'static str,
    not_callable_msg: &'static str,
    check_max_len: bool,
    check_species: bool,
}

const SPEC_MAP: MethodSpec = MethodSpec {
    name: "map",
    full_name: "Array.prototype.map",
    not_callable_msg: "Array.prototype.map callback is not callable",
    check_max_len: true,
    check_species: true,
};
const SPEC_FILTER: MethodSpec = MethodSpec {
    name: "filter",
    full_name: "Array.prototype.filter",
    not_callable_msg: "Array.prototype.filter callback is not callable",
    check_max_len: false,
    check_species: true,
};
const SPEC_FIND: MethodSpec = MethodSpec {
    name: "find",
    full_name: "Array.prototype.find",
    not_callable_msg: "Array.prototype.find callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_LAST: MethodSpec = MethodSpec {
    name: "findLast",
    full_name: "Array.prototype.findLast",
    not_callable_msg: "Array.prototype.findLast callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_LAST_INDEX: MethodSpec = MethodSpec {
    name: "findLastIndex",
    full_name: "Array.prototype.findLastIndex",
    not_callable_msg: "Array.prototype.findLastIndex callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_INDEX: MethodSpec = MethodSpec {
    name: "findIndex",
    full_name: "Array.prototype.findIndex",
    not_callable_msg: "Array.prototype.findIndex callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FOR_EACH: MethodSpec = MethodSpec {
    name: "forEach",
    full_name: "Array.prototype.forEach",
    not_callable_msg: "Array.prototype.forEach callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_SOME: MethodSpec = MethodSpec {
    name: "some",
    full_name: "Array.prototype.some",
    not_callable_msg: "Array.prototype.some callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_EVERY: MethodSpec = MethodSpec {
    name: "every",
    full_name: "Array.prototype.every",
    not_callable_msg: "Array.prototype.every callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_REDUCE: MethodSpec = MethodSpec {
    name: "reduce",
    full_name: "Array.prototype.reduce",
    not_callable_msg: "Array.prototype.reduce callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_REDUCE_RIGHT: MethodSpec = MethodSpec {
    name: "reduceRight",
    full_name: "Array.prototype.reduceRight",
    not_callable_msg: "Array.prototype.reduceRight callback is not callable",
    check_max_len: false,
    check_species: false,
};

struct ArrayIteration {
    receiver: Value,
    callback: Value,
    callback_this: Value,
    source_len: usize,
}

struct ArrayReduction {
    receiver: Value,
    callback: Value,
    source_len: usize,
}

fn prepare_array_iteration(
    spec: &MethodSpec,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayIteration, RuntimeError> {
    let source = array_like_length(this_value, spec.full_name, env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: spec.not_callable_msg.to_owned(),
        });
    }
    if spec.check_max_len && source.length > MAX_ARRAY_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    if spec.check_species {
        validate_array_species_constructor(source.receiver.clone(), spec.name, env)?;
    }
    Ok(ArrayIteration {
        receiver: source.receiver,
        source_len: source.length,
        callback,
        callback_this: argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
    })
}

fn prepare_array_reduction(
    spec: &MethodSpec,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayReduction, RuntimeError> {
    let source = array_like_length(this_value, spec.full_name, env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: spec.not_callable_msg.to_owned(),
        });
    }
    Ok(ArrayReduction {
        receiver: source.receiver,
        source_len: source.length,
        callback,
    })
}

/// The order `forEach` and its kin visit a source in. A large source that is
/// not dense is walked by the indices it has, not by its length.
fn present_elements(iteration: &ArrayIteration, env: &crate::context::Context<'_>) -> ElementOrder {
    let dense = || {
        iteration.receiver.as_array().is_some_and(|array| {
            array.with_plain_dense_elements(<[Value]>::len) == Some(iteration.source_len)
        })
    };
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT || dense() {
        ElementOrder::Forward
    } else {
        ElementOrder::Listed(sparse_iteration_indices(iteration, env))
    }
}

/// Calls the callback for each present element, in ascending order.
fn visit_present<S: ElementSink>(
    iteration: &ArrayIteration,
    sink: &mut S,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let order = present_elements(iteration, env);
    visit(iteration, order, Absent::Skip, sink, env)
}

fn visit<S: ElementSink>(
    iteration: &ArrayIteration,
    order: ElementOrder,
    absent: Absent,
    sink: &mut S,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let cursor = ElementCursor::new(&iteration.receiver, iteration.source_len, order, absent);
    run_element_loop(
        cursor,
        &iteration.callback,
        &iteration.callback_this,
        sink,
        env,
    )
}

/// `CreateDataProperty(result, index, value)` when `result` is an array that
/// can take it as a dense element, which nothing observes. Returns the value
/// otherwise.
#[inline(always)]
pub(super) fn define_directly(result: &Value, index: usize, value: Value) -> Result<(), Value> {
    let Some(array) = result.as_array() else {
        return Err(value);
    };
    let value = match array.try_define_plain_dense_index(index, value) {
        Ok(()) => return Ok(()),
        Err(value) => value,
    };
    if !array.dense_data_property_eligible(index) {
        return Err(value);
    }
    let stored = array.set(index, value);
    debug_assert!(stored, "an eligible index takes a dense element");
    Ok(())
}

struct MapResults {
    result: Value,
}

impl ElementSink for MapResults {
    const USES_ELEMENT: bool = false;

    #[inline(always)]
    fn accept(&mut self, index: usize, _element: &mut Value, result: Value) -> Flow {
        match define_directly(&self.result, index, result) {
            Ok(()) => Flow::Next,
            Err(result) => Flow::Host(result),
        }
    }

    fn accept_in_host(
        &mut self,
        index: usize,
        _element: &mut Value,
        result: Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        create_index_data_property_or_throw(self.result.clone(), index, result, env)
    }
}

struct FilterElements {
    result: Value,
    next_index: usize,
}

impl ElementSink for FilterElements {
    const USES_ELEMENT: bool = true;

    #[inline(always)]
    fn accept(&mut self, _index: usize, element: &mut Value, result: Value) -> Flow {
        if !is_truthy(&result) {
            return Flow::Next;
        }
        let selected = std::mem::replace(element, Value::undefined());
        match define_directly(&self.result, self.next_index, selected) {
            Ok(()) => {
                self.next_index += 1;
                Flow::Next
            }
            Err(selected) => Flow::Host(selected),
        }
    }

    fn accept_in_host(
        &mut self,
        _index: usize,
        _element: &mut Value,
        selected: Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        create_index_data_property_or_throw(self.result.clone(), self.next_index, selected, env)?;
        self.next_index += 1;
        Ok(())
    }
}

fn sparse_iteration_indices(
    iteration: &ArrayIteration,
    env: &crate::context::Context<'_>,
) -> Vec<usize> {
    match (iteration.receiver).view() {
        crate::ValueView::Array(array) => {
            let mut indices = array.present_indices();
            if let Some(prototype) = array_prototype(env) {
                indices.extend(
                    prototype
                        .own_property_names()
                        .into_iter()
                        .filter_map(|key| key.as_ascii()?.parse::<usize>().ok()),
                );
            }
            indices.retain(|index| *index < iteration.source_len);
            indices.sort_unstable();
            indices.dedup();
            indices
        }
        crate::ValueView::Object(object) => {
            numeric_indices_from_names(object.own_property_names(), iteration.source_len)
        }
        crate::ValueView::Function(function) => {
            numeric_indices_from_names(function.own_property_names(), iteration.source_len)
        }
        _ => (0..iteration.source_len).collect(),
    }
}

fn numeric_indices_from_names(names: Vec<crate::JsString>, length: usize) -> Vec<usize> {
    let mut indices: Vec<_> = names
        .into_iter()
        .filter_map(|key| key.as_ascii()?.parse::<usize>().ok())
        .filter(|index| *index < length)
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
}

pub(crate) fn native_array_prototype_map(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_MAP, this_value, argument_values, env)?;
    let result =
        array_species_create(iteration.receiver.clone(), iteration.source_len, "map", env)?;
    let mut sink = MapResults { result };
    visit_present(&iteration, &mut sink, env)?;
    Ok(sink.result)
}

pub(crate) fn native_array_prototype_filter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FILTER, this_value, argument_values, env)?;
    let result = array_species_create(iteration.receiver.clone(), 0, "filter", env)?;
    let mut sink = FilterElements {
        result,
        next_index: 0,
    };
    visit_present(&iteration, &mut sink, env)?;
    Ok(sink.result)
}

pub(crate) fn native_array_prototype_find(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND, this_value, argument_values, env)?;
    let mut search = Search::<true>::new(true);
    visit(
        &iteration,
        ElementOrder::Forward,
        Absent::Read,
        &mut search,
        env,
    )?;
    Ok(search.into_element())
}

pub(crate) fn native_array_prototype_find_last(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND_LAST, this_value, argument_values, env)?;
    let mut search = Search::<true>::new(true);
    visit(
        &iteration,
        ElementOrder::Reverse,
        Absent::Read,
        &mut search,
        env,
    )?;
    Ok(search.into_element())
}

pub(crate) fn native_array_prototype_find_last_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration =
        prepare_array_iteration(&SPEC_FIND_LAST_INDEX, this_value, argument_values, env)?;
    let mut search = Search::<false>::new(true);
    visit(
        &iteration,
        ElementOrder::Reverse,
        Absent::Read,
        &mut search,
        env,
    )?;
    Ok(search.into_index())
}

pub(crate) fn native_array_prototype_find_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND_INDEX, this_value, argument_values, env)?;
    let mut search = Search::<false>::new(true);
    visit(
        &iteration,
        ElementOrder::Forward,
        Absent::Read,
        &mut search,
        env,
    )?;
    Ok(search.into_index())
}

pub(crate) fn native_array_prototype_for_each(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FOR_EACH, this_value, argument_values, env)?;
    visit_present(&iteration, &mut IgnoreResults, env)?;
    Ok(Value::undefined())
}

pub(crate) fn native_array_prototype_some(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_SOME, this_value, argument_values, env)?;
    let mut search = Search::<false>::new(true);
    visit_present(&iteration, &mut search, env)?;
    Ok(Value::boolean(search.is_found()))
}

pub(crate) fn native_array_prototype_every(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_EVERY, this_value, argument_values, env)?;
    let mut search = Search::<false>::new(false);
    visit_present(&iteration, &mut search, env)?;
    Ok(Value::boolean(!search.is_found()))
}

pub(crate) fn native_array_prototype_reduce(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let reduction = prepare_array_reduction(&SPEC_REDUCE, this_value, argument_values, env)?;
    reduce_elements(
        &reduction,
        ElementOrder::Forward,
        argument_values.get(1),
        env,
    )
}

pub(crate) fn native_array_prototype_reduce_right(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let reduction = prepare_array_reduction(&SPEC_REDUCE_RIGHT, this_value, argument_values, env)?;
    reduce_elements(
        &reduction,
        ElementOrder::Reverse,
        argument_values.get(1),
        env,
    )
}

fn reduce_elements(
    reduction: &ArrayReduction,
    order: ElementOrder,
    initial: Option<&Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut cursor = ElementCursor::new(
        &reduction.receiver,
        reduction.source_len,
        order,
        Absent::Skip,
    );
    let initial = match initial {
        Some(initial) => initial.clone(),
        None => cursor.take_first(env)?.ok_or_else(|| RuntimeError {
            thrown: None,
            message: "Reduce of empty array with no initial value".to_owned(),
        })?,
    };
    run_reduction(cursor, &reduction.callback, initial, env)
}
