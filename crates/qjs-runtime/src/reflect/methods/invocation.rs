use crate::{
    PropertyKey, RuntimeError, Value,
    array::{array_like_values_from_array, array_like_values_from_receiver},
    construct_function, ensure_constructor, property_value_key, symbol, to_length_with_env,
};

pub(crate) fn native_reflect_apply(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let callable = match (target).view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    };
    if !callable {
        return Err(RuntimeError {
            thrown: None,
            message: "Reflect.apply target is not callable".to_owned(),
        });
    }

    let this_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let arguments_list = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let arguments = reflect_argument_list(arguments_list, "Reflect.apply", env)?;

    crate::call_function(target, this_value, arguments, env, false)
}

pub(crate) fn native_reflect_construct(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_constructor(&target, "target")?;

    let new_target = argument_values
        .get(2)
        .cloned()
        .unwrap_or_else(|| target.clone());
    ensure_reflect_constructor(&new_target, "newTarget")?;

    let arguments_list = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let arguments = reflect_argument_list(arguments_list, "Reflect.construct", env)?;

    construct_function(target, new_target, arguments, env)
}

pub(crate) fn ensure_reflect_constructor(value: &Value, name: &str) -> Result<(), RuntimeError> {
    ensure_constructor(value).map_err(|_| RuntimeError {
        thrown: None,
        message: format!("Reflect.construct {name} is not a constructor"),
    })
}

fn ensure_reflect_object_argument_list(value: &Value, name: &str) -> Result<(), RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            Err(RuntimeError {
                thrown: None,
                message: format!("{name} argument list must be an object"),
            })
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => Ok(()),
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => Err(RuntimeError {
            thrown: None,
            message: format!("{name} argument list must be an object"),
        }),
    }
}

pub(crate) fn reflect_argument_list(
    value: Value,
    name: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    ensure_reflect_object_argument_list(&value, name)?;
    match value.into_owned() {
        crate::ValueOwned::Array(array) => {
            let length = array.len();
            array_like_values_from_array(array, length, env)
        }
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => {
            let value = value.into_value();
            let length = to_length_with_env(
                property_value_key(value.clone(), &PropertyKey::String("length".into()), env)?,
                env,
            )?;
            array_like_values_from_receiver(value, length, env)
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => {
            unreachable!("argument list was validated before collection")
        }
    }
}
