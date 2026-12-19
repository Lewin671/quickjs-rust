//! `Iterator.zip` construction and advancement.

use std::collections::HashMap;

use crate::{
    ArrayRef, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    property_value, property_value_key, symbol,
};

use super::protocol::{iterator_close, iterator_close_on_throw, iterator_step, iterator_value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZipMode {
    Shortest,
    Longest,
    Strict,
}

impl ZipMode {
    fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "shortest" => Self::Shortest,
            "longest" => Self::Longest,
            "strict" => Self::Strict,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ZipResultKind {
    Array,
    Keyed,
}

#[derive(Clone)]
struct IteratorRecord {
    iterator: Value,
    next: Value,
}

#[derive(Clone)]
enum ZipRecord {
    Iterator(Box<IteratorRecord>),
    Array { elements: ArrayRef, index: usize },
}

#[derive(Clone)]
struct ZipEntry {
    record: ZipRecord,
    open: bool,
}

pub(crate) struct ZipState {
    records: Vec<ZipEntry>,
    keys: Vec<PropertyKey>,
    padding: Vec<Value>,
    mode: ZipMode,
    result_kind: ZipResultKind,
}

/// `Iterator.zip(iterables, options)`.
pub(super) fn native_iterator_zip(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iterables = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_object_value(&iterables) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Iterator.zip iterables must be an object".to_owned(),
        });
    }
    let options = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let (mode, padding_option) = zip_options(options, env)?;

    let input_record = get_iterator(iterables, env)?;
    let mut records = Vec::new();
    loop {
        let next = match iterator_step(&input_record.iterator, &input_record.next, env) {
            Ok(next) => next,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        };
        let Some(result) = next else {
            break;
        };
        let item = match iterator_value(result, env) {
            Ok(item) => item,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        };
        let record = match get_iterator_flattenable_record(item, env) {
            Ok(record) => record,
            Err(error) => {
                let mut to_close = Vec::with_capacity(records.len() + 1);
                to_close.push(input_record.clone());
                to_close.extend(records.iter().filter_map(iterator_record_from_zip_record));
                return Err(close_iterators(to_close.iter(), error, env));
            }
        };
        records.push(record);
    }

    let padding = if mode == ZipMode::Longest {
        match zip_padding(padding_option, records.len(), env) {
            Ok(padding) => padding,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        }
    } else {
        Vec::new()
    };

    Ok(Value::object(zip_helper(
        records,
        Vec::new(),
        padding,
        mode,
        ZipResultKind::Array,
        env,
    )))
}

/// `Iterator.zipKeyed(iterables, options)`.
pub(super) fn native_iterator_zip_keyed(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iterables = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_object_value(&iterables) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Iterator.zipKeyed iterables must be an object".to_owned(),
        });
    }
    let options = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let (mode, padding_option) = zip_options(options, env)?;

    let all_keys = own_property_keys(iterables.clone(), env)?;
    let mut keys = Vec::new();
    let mut records = Vec::new();
    for key in all_keys {
        let descriptor = match own_property_descriptor_key_trap(iterables.clone(), &key, env) {
            Ok(descriptor) => descriptor,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        };
        if !descriptor.is_some_and(|descriptor| descriptor.enumerable) {
            continue;
        }
        let value = match property_value_key(iterables.clone(), &key, env) {
            Ok(value) => value,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        };
        if matches!(value.view(), crate::ValueView::Undefined) {
            continue;
        }
        let record = match get_iterator_flattenable_record(value, env) {
            Ok(record) => record,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        };
        keys.push(key);
        records.push(record);
    }

    let padding = if mode == ZipMode::Longest {
        match keyed_zip_padding(padding_option, &keys, env) {
            Ok(padding) => padding,
            Err(error) => return Err(close_zip_records(records.iter(), error, env)),
        }
    } else {
        Vec::new()
    };

    Ok(Value::object(zip_helper(
        records,
        keys,
        padding,
        mode,
        ZipResultKind::Keyed,
        env,
    )))
}

fn zip_options(
    options: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(ZipMode, Value), RuntimeError> {
    if !matches!(options.view(), crate::ValueView::Undefined) && !is_object_value(&options) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Iterator.zip options must be undefined or an object".to_owned(),
        });
    }
    let options = if matches!(options.view(), crate::ValueView::Undefined) {
        None
    } else {
        Some(options)
    };
    let raw_mode = match &options {
        Some(options) => property_value(options.clone(), "mode", env)?,
        None => Value::undefined(),
    };
    let mode = match raw_mode.into_owned() {
        crate::ValueOwned::Undefined => ZipMode::Shortest,
        crate::ValueOwned::String(mode) => {
            mode.as_ascii()
                .and_then(ZipMode::from_tag)
                .ok_or_else(|| RuntimeError {
                    thrown: None,
                    message: "TypeError: invalid Iterator.zip mode".to_owned(),
                })?
        }
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: invalid Iterator.zip mode".to_owned(),
            });
        }
    };
    let padding = if mode == ZipMode::Longest {
        match &options {
            Some(options) => {
                let padding = property_value(options.clone(), "padding", env)?;
                if !matches!(padding.view(), crate::ValueView::Undefined)
                    && !is_object_value(&padding)
                {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "TypeError: Iterator.zip padding must be undefined or an object"
                            .to_owned(),
                    });
                }
                padding
            }
            None => Value::undefined(),
        }
    } else {
        Value::undefined()
    };
    Ok((mode, padding))
}

fn get_iterator(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<IteratorRecord, RuntimeError> {
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "iterator symbol is unavailable".to_owned(),
        });
    };
    let method = property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    if matches!(
        method.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) || !is_callable_value(&method)
    {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: value is not iterable".to_owned(),
        });
    }
    let iterator = call_function(method, value, Vec::new(), env, false)?;
    if !is_object_value(&iterator) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator method must return an object".to_owned(),
        });
    }
    let next = property_value(iterator.clone(), "next", env)?;
    Ok(IteratorRecord { iterator, next })
}

fn get_iterator_flattenable_record(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<ZipRecord, RuntimeError> {
    if !is_object_value(&value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Iterator.zip item must be an object".to_owned(),
        });
    }
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "iterator symbol is unavailable".to_owned(),
        });
    };
    let method = property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    if matches!(method.view(), crate::ValueView::Function(function) if function.native_kind() == Some(NativeFunction::ArrayPrototypeValues))
        && let crate::ValueView::Array(elements) = value.view()
    {
        return Ok(ZipRecord::Array {
            elements: elements.clone(),
            index: 0,
        });
    }
    let iterator = if matches!(
        method.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        value
    } else {
        if !is_callable_value(&method) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Iterator.zip item is not iterable".to_owned(),
            });
        }
        let iterator = call_function(method, value, Vec::new(), env, false)?;
        if !is_object_value(&iterator) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: iterator method must return an object".to_owned(),
            });
        }
        iterator
    };
    let next = property_value(iterator.clone(), "next", env)?;
    Ok(ZipRecord::Iterator(Box::new(IteratorRecord {
        iterator,
        next,
    })))
}

fn iterator_step_value(
    record: &IteratorRecord,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let Some(result) = iterator_step(&record.iterator, &record.next, env)? else {
        return Ok(None);
    };
    Ok(Some(iterator_value(result, env)?))
}

fn close_iterators<'a>(
    records: impl Iterator<Item = &'a IteratorRecord>,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> RuntimeError {
    let mut completion = error;
    let records = records.cloned().collect::<Vec<_>>();
    for record in records.iter().rev() {
        completion = iterator_close_on_throw(&record.iterator, completion, env);
    }
    completion
}

fn iterator_record_from_zip_record(record: &ZipRecord) -> Option<IteratorRecord> {
    match record {
        ZipRecord::Iterator(record) => Some(record.as_ref().clone()),
        ZipRecord::Array { .. } => None,
    }
}

fn close_zip_records<'a>(
    records: impl Iterator<Item = &'a ZipRecord>,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> RuntimeError {
    let mut completion = error;
    let records = records
        .filter_map(iterator_record_from_zip_record)
        .collect::<Vec<_>>();
    for record in records.iter().rev() {
        completion = iterator_close_on_throw(&record.iterator, completion, env);
    }
    completion
}

fn zip_padding(
    padding_option: Value,
    count: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if matches!(padding_option.view(), crate::ValueView::Undefined) {
        return Ok(vec![Value::undefined(); count]);
    }
    let record = get_iterator(padding_option, env)?;
    let mut padding = Vec::with_capacity(count);
    let mut using_iterator = true;
    for _ in 0..count {
        if using_iterator {
            match iterator_step_value(&record, env)? {
                Some(value) => padding.push(value),
                None => {
                    using_iterator = false;
                    padding.push(Value::undefined());
                }
            }
        } else {
            padding.push(Value::undefined());
        }
    }
    if using_iterator {
        iterator_close(&record.iterator, env)?;
    }
    Ok(padding)
}

fn keyed_zip_padding(
    padding_option: Value,
    keys: &[PropertyKey],
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if matches!(padding_option.view(), crate::ValueView::Undefined) {
        return Ok(vec![Value::undefined(); keys.len()]);
    }
    keys.iter()
        .map(|key| property_value_key(padding_option.clone(), key, env))
        .collect()
}

fn zip_helper(
    records: Vec<ZipRecord>,
    keys: Vec<PropertyKey>,
    padding: Vec<Value>,
    mode: ZipMode,
    result_kind: ZipResultKind,
    env: &crate::context::Context<'_>,
) -> ObjectRef {
    let helper = ObjectRef::with_prototype(
        HashMap::new(),
        super::iterator_helper_prototype(env),
        env.realm().atoms(),
    );
    helper.init_iterator_helper(crate::value::IteratorHelperState::Zip(ZipState {
        records: records
            .into_iter()
            .map(|record| ZipEntry { record, open: true })
            .collect(),
        keys,
        padding,
        mode,
        result_kind,
    }));
    helper
}

fn with_zip_state_mut<R>(helper: &ObjectRef, f: impl FnOnce(&mut ZipState) -> R) -> Option<R> {
    let slots = helper.iterator_helper_slots()?;
    let mut state = slots.state.borrow_mut();
    match &mut *state {
        crate::value::IteratorHelperState::Zip(zip) => Some(f(zip)),
        _ => None,
    }
}

pub(super) fn close_open_zip_iterators(
    helper: &ObjectRef,
    except: Option<usize>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let Some(result) = with_zip_state_mut(helper, |state| {
        close_open_zip_iterators_state(state, except, env)
    }) else {
        return Err(invalid_zip_state());
    };
    result
}

fn close_open_zip_iterators_state(
    state: &mut ZipState,
    except: Option<usize>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let mut completion = None;
    for (index, entry) in state.records.iter_mut().enumerate().rev() {
        if Some(index) == except || !entry.open {
            continue;
        }
        entry.open = false;
        if let ZipRecord::Iterator(record) = &entry.record {
            completion = match completion {
                Some(error) => Some(iterator_close_on_throw(&record.iterator, error, env)),
                None => iterator_close(&record.iterator, env).err(),
            };
        }
    }
    match completion {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn close_open_zip_iterators_on_throw(
    state: &mut ZipState,
    except: Option<usize>,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> RuntimeError {
    let mut completion = error;
    for (index, entry) in state.records.iter_mut().enumerate().rev() {
        if Some(index) == except || !entry.open {
            continue;
        }
        entry.open = false;
        if let ZipRecord::Iterator(record) = &entry.record {
            completion = iterator_close_on_throw(&record.iterator, completion, env);
        }
    }
    completion
}

pub(super) fn advance_zip(
    helper: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let Some(result) = with_zip_state_mut(helper, |state| advance_zip_state(state, env)) else {
        return Err(invalid_zip_state());
    };
    result
}

fn advance_zip_state(
    state: &mut ZipState,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let count = state.records.len();
    if count == 0 {
        return Ok(None);
    }
    let mode = state.mode;
    let mut values = Vec::with_capacity(count);
    let mut produced_value = false;

    for index in 0..count {
        if !state.records[index].open {
            debug_assert!(mode == ZipMode::Longest);
            values.push(zip_padding_value(state, index));
            continue;
        }
        match zip_record_step_value(&mut state.records[index].record, env) {
            Ok(Some(value)) => {
                produced_value = true;
                values.push(value);
            }
            Ok(None) => {
                state.records[index].open = false;
                match mode {
                    ZipMode::Shortest => {
                        close_open_zip_iterators_state(state, Some(index), env)?;
                        return Ok(None);
                    }
                    ZipMode::Longest => values.push(zip_padding_value(state, index)),
                    ZipMode::Strict => {
                        if index != 0 {
                            let error = RuntimeError {
                                thrown: None,
                                message: "TypeError: Iterator.zip strict mode length mismatch"
                                    .to_owned(),
                            };
                            return Err(close_open_zip_iterators_on_throw(
                                state,
                                Some(index),
                                error,
                                env,
                            ));
                        }
                        for next_index in 1..count {
                            if !state.records[next_index].open {
                                continue;
                            }
                            match zip_record_step_value(&mut state.records[next_index].record, env)
                            {
                                Ok(Some(_)) => {
                                    let error = RuntimeError {
                                        thrown: None,
                                        message:
                                            "TypeError: Iterator.zip strict mode length mismatch"
                                                .to_owned(),
                                    };
                                    return Err(close_open_zip_iterators_on_throw(
                                        state, None, error, env,
                                    ));
                                }
                                Ok(None) => state.records[next_index].open = false,
                                Err(error) => {
                                    state.records[next_index].open = false;
                                    return Err(close_open_zip_iterators_on_throw(
                                        state, None, error, env,
                                    ));
                                }
                            }
                        }
                        return Ok(None);
                    }
                }
            }
            Err(error) => {
                state.records[index].open = false;
                return Err(close_open_zip_iterators_on_throw(state, None, error, env));
            }
        }
    }

    if mode == ZipMode::Longest && !produced_value {
        return Ok(None);
    }
    Ok(Some(zip_result(
        env.realm(),
        state.result_kind,
        &state.keys,
        values,
        env.realm().atoms(),
    )))
}

fn zip_record_step_value(
    record: &mut ZipRecord,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    match record {
        ZipRecord::Iterator(record) => {
            let Some(result) = iterator_step(&record.iterator, &record.next, env)? else {
                return Ok(None);
            };
            Ok(Some(iterator_value(result, env)?))
        }
        ZipRecord::Array {
            elements,
            index: next_index,
        } => {
            let length = elements.len();
            if *next_index >= length {
                return Ok(None);
            }
            let index = *next_index;
            *next_index += 1;
            let value = elements.plain_dense_index_value(index).map_or_else(
                || {
                    crate::property::property_index_value(
                        Value::array(elements.clone()),
                        index,
                        env,
                    )
                },
                Ok,
            )?;
            Ok(Some(value))
        }
    }
}

fn zip_padding_value(state: &ZipState, index: usize) -> Value {
    state
        .padding
        .get(index)
        .cloned()
        .unwrap_or(Value::undefined())
}

fn zip_result(
    realm: &crate::function::Realm,
    result_kind: ZipResultKind,
    keys: &[PropertyKey],
    values: Vec<Value>,
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    if result_kind == ZipResultKind::Array {
        return Value::array(ArrayRef::new(realm, values));
    }

    let result = ObjectRef::with_prototype(HashMap::new(), None, domain);
    for (index, value) in values.into_iter().enumerate() {
        let Some(key) = keys.get(index).cloned() else {
            continue;
        };
        match key {
            PropertyKey::Index(idx) => {
                result.define_index_property(idx, Property::enumerable(value));
            }
            PropertyKey::String(key) => {
                result.define_js_property(&key, Property::enumerable(value));
            }
            PropertyKey::Symbol(symbol) => {
                result.define_symbol_property(symbol, Property::enumerable(value));
            }
        }
    }
    Value::object(result)
}

fn invalid_zip_state() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: invalid Iterator.zip helper state".to_owned(),
    }
}

fn own_property_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    if let crate::ValueOwned::Proxy(proxy) = value.clone().into_owned() {
        return crate::proxy::proxy_own_keys(proxy, env);
    }
    let names = match value.clone().into_owned() {
        crate::ValueOwned::Object(object) => object.own_property_names(),
        crate::ValueOwned::Map(map) => map.object().own_property_names(),
        crate::ValueOwned::Set(set) => set.object().own_property_names(),
        crate::ValueOwned::Array(elements) => crate::array_own_property_names(&elements),
        crate::ValueOwned::Function(function) => crate::function_own_property_names(&function),
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Iterator.zipKeyed iterables must be an object".to_owned(),
            });
        }
    };
    let symbols = match value.into_owned() {
        crate::ValueOwned::Object(object) => object.own_property_symbols(),
        crate::ValueOwned::Map(map) => map.object().own_property_symbols(),
        crate::ValueOwned::Set(set) => set.object().own_property_symbols(),
        crate::ValueOwned::Array(elements) => elements.own_property_symbols(),
        crate::ValueOwned::Function(function) => crate::function_own_property_symbols(&function),
        _ => Vec::new(),
    };
    Ok(names
        .into_iter()
        .map(PropertyKey::String)
        .chain(symbols.into_iter().map(PropertyKey::Symbol))
        .collect())
}

fn own_property_descriptor_key_trap(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    if let crate::ValueOwned::Proxy(proxy) = value.clone().into_owned() {
        crate::proxy::proxy_get_own_property_descriptor(proxy, key, env, |target, env| {
            crate::object::own_property_descriptor_key(target, key, env)
        })
    } else {
        crate::object::own_property_descriptor_key(value, key, env)
    }
}

fn is_object_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn is_callable_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

impl ZipState {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for entry in &self.records {
            match &entry.record {
                ZipRecord::Iterator(rec) => {
                    visitor.visit_value(&rec.iterator);
                    visitor.visit_value(&rec.next);
                }
                ZipRecord::Array { elements, .. } => {
                    visitor.visit_array(elements);
                }
            }
        }
        for key in &self.keys {
            if let PropertyKey::Symbol(symbol) = key {
                visitor.visit_object(symbol);
            }
        }
        for value in &self.padding {
            visitor.visit_value(value);
        }
    }

    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for entry in self.records.drain(..) {
            match entry.record {
                ZipRecord::Iterator(mut rec) => {
                    crate::value::teardown::defer_if_last(&mut rec.iterator, pending);
                    crate::value::teardown::defer_if_last(&mut rec.next, pending);
                }
                ZipRecord::Array { elements, .. } => {
                    crate::value::teardown::defer_array_if_last(elements, pending);
                }
            }
        }
        for key in self.keys.drain(..) {
            if let PropertyKey::Symbol(symbol) = key {
                crate::value::teardown::defer_object_if_last(symbol, pending);
            }
        }
        for mut value in self.padding.drain(..) {
            crate::value::teardown::defer_if_last(&mut value, pending);
        }
    }
}
