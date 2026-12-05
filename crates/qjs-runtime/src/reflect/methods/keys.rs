use crate::reflect::target::ensure_reflect_object_target;
use crate::{PropertyKey, RuntimeError, Value};

pub(crate) fn native_reflect_own_keys(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.ownKeys")?;

    // An exotic Proxy consults its `ownKeys` trap, returning a validated mix of
    // string and symbol keys in trap order.
    if let crate::ValueView::Proxy(proxy) = (target).view() {
        let keys = crate::proxy::proxy_own_keys(proxy.clone(), env)?;
        return Ok(Value::array(crate::ArrayRef::new(
            env.realm(),
            keys.into_iter()
                .map(|key| match key {
                    PropertyKey::String(name) => Value::string(name),
                    PropertyKey::Symbol(symbol) => Value::object(symbol),
                })
                .collect(),
        )));
    }

    let names = match target.clone().into_owned() {
        crate::ValueOwned::Object(object) if crate::typed_array::is_typed_array_object(&object) => {
            crate::typed_array::typed_array_own_property_names(&object)
        }
        crate::ValueOwned::Object(object) => object.own_property_names(),
        crate::ValueOwned::Map(map) => map.object().own_property_names(),
        crate::ValueOwned::Set(set) => set.object().own_property_names(),
        crate::ValueOwned::Array(elements) => crate::array_own_property_names(&elements),
        crate::ValueOwned::Function(function) => crate::function_own_property_names(&function),
        crate::ValueOwned::Proxy(_)
        | crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => {
            unreachable!("target was validated before own key enumeration")
        }
    };
    let symbols = match target.into_owned() {
        crate::ValueOwned::Object(object) => object.own_property_symbols(),
        crate::ValueOwned::Map(map) => map.object().own_property_symbols(),
        crate::ValueOwned::Set(set) => set.object().own_property_symbols(),
        crate::ValueOwned::Array(elements) => elements.own_property_symbols(),
        crate::ValueOwned::Function(function) => crate::function_own_property_symbols(&function),
        crate::ValueOwned::Proxy(_)
        | crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => {
            unreachable!("target was validated before own key enumeration")
        }
    };

    Ok(Value::array(crate::ArrayRef::new(
        env.realm(),
        names
            .into_iter()
            .map(Value::string)
            .chain(symbols.into_iter().map(Value::object))
            .collect(),
    )))
}
