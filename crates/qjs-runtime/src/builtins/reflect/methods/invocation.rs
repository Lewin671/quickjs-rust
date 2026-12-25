use crate::conversion::arg;
use crate::property::is_object_value;
use crate::{
    PropertyKey, RuntimeError, Value,
    array::{array_like_values_from_array, array_like_values_from_receiver},
    construct_function, ensure_constructor, property_value_key, to_length_with_env,
};

pub(crate) fn native_reflect_apply(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = arg(argument_values, 0);
    let callable = match (target).view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    };
    if !callable {
        return Err(RuntimeError::msg("Reflect.apply target is not callable"));
    }

    let this_value = arg(argument_values, 1);
    let arguments_list = arg(argument_values, 2);
    let arguments = reflect_argument_list(arguments_list, "Reflect.apply", env)?;

    crate::call_function(target, this_value, arguments, env, false)
}

pub(crate) fn native_reflect_construct(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = arg(argument_values, 0);
    ensure_reflect_constructor(&target, "target")?;

    let new_target = argument_values
        .get(2)
        .cloned()
        .unwrap_or_else(|| target.clone());
    ensure_reflect_constructor(&new_target, "newTarget")?;

    let arguments_list = arg(argument_values, 1);
    let arguments = reflect_argument_list(arguments_list, "Reflect.construct", env)?;

    construct_function(target, new_target, arguments, env)
}

pub(crate) fn ensure_reflect_constructor(value: &Value, name: &str) -> Result<(), RuntimeError> {
    ensure_constructor(value).map_err(|_| {
        RuntimeError::msg_fmt(format_args!(
            "Reflect.construct {name} is not a constructor"
        ))
    })
}

fn ensure_reflect_object_argument_list(value: &Value, name: &str) -> Result<(), RuntimeError> {
    if is_object_value(value) {
        return Ok(());
    }
    Err(RuntimeError::msg_fmt(format_args!(
        "{name} argument list must be an object"
    )))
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
