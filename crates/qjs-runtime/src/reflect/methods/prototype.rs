use crate::{RuntimeError, Value, array_prototype, symbol};

pub(crate) fn native_reflect_get_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(crate::ValueView::Proxy(proxy)) = argument_values.first().as_ref().map(|v| v.view())
    {
        return crate::proxy::proxy_get_prototype_of(proxy.clone(), env);
    }
    match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(object)) if symbol::is_symbol_primitive(object) => {
            Err(RuntimeError {
                thrown: None,
                message: "Reflect.getPrototypeOf target must be an object".to_owned(),
            })
        }
        Some(crate::ValueView::Object(object)) => Ok(object
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Map(map)) => Ok(map
            .object()
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Set(set)) => Ok(set
            .object()
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Array(elements)) => Ok(match elements.prototype_slot_override() {
            Some(slot) => slot
                .map(|prototype| prototype.to_value())
                .unwrap_or(Value::null()),
            None => array_prototype(env)
                .map(Value::object)
                .unwrap_or(Value::null()),
        }),
        Some(crate::ValueView::Function(function)) => Ok(crate::value_prototype_slot(
            Value::function(function.clone()),
            env,
        )
        .map(|prototype| prototype.to_value())
        .unwrap_or(Value::null())),
        _ => Err(RuntimeError {
            thrown: None,
            message: "Reflect.getPrototypeOf target must be an object".to_owned(),
        }),
    }
}

pub(crate) fn native_reflect_set_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let prototype_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    match (prototype_value).view() {
        crate::ValueView::Object(prototype) if symbol::is_symbol_primitive(prototype) => {
            return Err(RuntimeError {
                thrown: None,
                message: "Reflect.setPrototypeOf prototype must be an object or null".to_owned(),
            });
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Proxy(_)
        | crate::ValueView::Null => {}
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "Reflect.setPrototypeOf prototype must be an object or null".to_owned(),
            });
        }
    }

    let success = match (target).view() {
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            return Err(RuntimeError {
                thrown: None,
                message: "Reflect.setPrototypeOf target must be an object".to_owned(),
            });
        }
        crate::ValueView::Proxy(proxy) => {
            crate::proxy::proxy_set_prototype_of(proxy.clone(), prototype_value, env)?
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_) => {
            crate::object::ordinary_set_prototype_of(&target, prototype_value, env)?
        }
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: "Reflect.setPrototypeOf target must be an object".to_owned(),
            });
        }
    };

    Ok(Value::boolean(success))
}
