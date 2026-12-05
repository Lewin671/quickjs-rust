use std::collections::HashMap;

use crate::{JsString, ObjectRef, RuntimeError, Value, value::StringIteratorSlots};

pub(crate) fn native_string_prototype_iterator(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = super::indexing::this_js_string_value(this_value, env)?;
    let prototype = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::String,
    );
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_string_iterator_slots(StringIteratorSlots {
        string: source,
        next_index: 0,
        done: false,
    });
    Ok(Value::object(iterator))
}

pub(crate) fn native_string_iterator_next(this_value: Value) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(iterator) = this_value.into_owned() else {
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
        return Ok(iterator_result(
            Value::undefined(),
            true,
            &iterator.domain(),
        ));
    }

    let index = slots.next_index;
    let Some((code_point, next_index)) = slots.string.units().code_point_step_at(index) else {
        iterator.update_string_iterator_slots(|state| state.done = true);
        return Ok(iterator_result(
            Value::undefined(),
            true,
            &iterator.domain(),
        ));
    };

    iterator.update_string_iterator_slots(|state| state.next_index = next_index);
    let value = JsString::from_code_point(code_point);
    Ok(iterator_result(
        Value::string(value),
        false,
        &iterator.domain(),
    ))
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::boolean(done)),
    ];
    Value::object(ObjectRef::new_ordered(properties, domain))
}
