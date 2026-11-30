use std::collections::HashMap;

use crate::{ObjectRef, RuntimeError, Value, value::StringIteratorSlots};

use super::{push_code_point, string_code_units, string_from_code_units};

pub(crate) fn native_string_prototype_iterator(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = super::indexing::this_string_value(this_value, env)?;
    let prototype = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::String,
    );
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_string_iterator_slots(StringIteratorSlots {
        string: source.into(),
        next_index: 0,
        done: false,
    });
    Ok(Value::Object(iterator))
}

pub(crate) fn native_string_iterator_next(this_value: Value) -> Result<Value, RuntimeError> {
    let Value::Object(iterator) = this_value else {
        return Err(RuntimeError {
            thrown: None,
            message: "String iterator next called on non-object".to_owned(),
        });
    };
    let Some(slots) = iterator.string_iterator_slots() else {
        return Err(RuntimeError {
            thrown: None,
            message: "String iterator is missing internal state".to_owned(),
        });
    };
    if slots.done {
        return Ok(iterator_result(Value::Undefined, true, &iterator.domain()));
    }

    let index = slots.next_index;
    let code_units = string_code_units(&slots.string);
    if index >= code_units.len() {
        iterator.update_string_iterator_slots(|state| state.done = true);
        return Ok(iterator_result(Value::Undefined, true, &iterator.domain()));
    }

    let width = if is_leading_surrogate(code_units[index])
        && code_units
            .get(index + 1)
            .is_some_and(|unit| is_trailing_surrogate(*unit))
    {
        2
    } else {
        1
    };
    iterator.update_string_iterator_slots(|state| state.next_index = index + width);
    let value = if width == 2 {
        string_from_surrogate_pair(code_units[index], code_units[index + 1])
    } else {
        string_from_code_units(&code_units[index..index + width])
    };
    Ok(iterator_result(
        Value::String(value.into()),
        false,
        &iterator.domain(),
    ))
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::Boolean(done)),
    ];
    Value::Object(ObjectRef::new_ordered(properties, domain))
}

fn is_leading_surrogate(code_unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&code_unit)
}

fn is_trailing_surrogate(code_unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&code_unit)
}

fn string_from_surrogate_pair(high: u16, low: u16) -> String {
    let code_point = 0x10000 + ((u32::from(high) - 0xD800) << 10) + u32::from(low) - 0xDC00;
    let mut result = String::new();
    push_code_point(&mut result, code_point);
    result
}
