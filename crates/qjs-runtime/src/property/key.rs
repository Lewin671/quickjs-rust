use crate::{
    JsString, ObjectRef, PreferredType, RuntimeError, Value, number, symbol, to_primitive_with_hint,
};

#[derive(Clone, Debug)]
pub(crate) enum PropertyKey {
    String(JsString),
    Symbol(ObjectRef),
}

impl PropertyKey {
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::String(key) => Value::string(key),
            Self::Symbol(symbol) => Value::object(symbol),
        }
    }
}

impl From<JsString> for PropertyKey {
    #[inline]
    fn from(key: JsString) -> Self {
        Self::String(key)
    }
}

impl From<String> for PropertyKey {
    #[inline]
    fn from(key: String) -> Self {
        Self::String(JsString::from(key))
    }
}

impl From<&str> for PropertyKey {
    #[inline]
    fn from(key: &str) -> Self {
        Self::String(JsString::from(key))
    }
}

pub(crate) fn to_property_key_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<PropertyKey, RuntimeError> {
    let value = match try_to_property_key_without_coercion(value) {
        Ok(key) => return Ok(key),
        Err(value) => value,
    };
    let primitive = match value.into_owned() {
        value @ (crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_)) => {
            to_primitive_with_hint(value.into_value(), PreferredType::String, env)?
        }
        value => value.into_value(),
    };

    try_to_property_key_without_coercion(primitive).map_err(|_| RuntimeError {
        thrown: None,
        message: "unsupported property key".to_owned(),
    })
}

/// Converts values whose property-key conversion cannot execute JavaScript.
/// Object-like values are returned unchanged for the caller's coercion path.
pub(crate) fn try_to_property_key_without_coercion(value: Value) -> Result<PropertyKey, Value> {
    match value.into_owned() {
        crate::ValueOwned::String(value) => Ok(PropertyKey::String(value)),
        crate::ValueOwned::Number(number) => Ok(PropertyKey::String(
            number::number_to_js_string(number).into(),
        )),
        crate::ValueOwned::BigInt(value) => Ok(PropertyKey::String(value.to_string().into())),
        crate::ValueOwned::Boolean(true) => Ok(PropertyKey::String("true".into())),
        crate::ValueOwned::Boolean(false) => Ok(PropertyKey::String("false".into())),
        crate::ValueOwned::Null => Ok(PropertyKey::String("null".into())),
        crate::ValueOwned::Undefined => Ok(PropertyKey::String("undefined".into())),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Ok(PropertyKey::Symbol(object))
        }
        value @ (crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_)) => {
            let value = value.into_value();
            Err(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{PropertyKey, try_to_property_key_without_coercion};
    use crate::{JsString, ObjectRef, Value};

    #[test]
    fn primitive_property_keys_need_no_observable_coercion() {
        for (value, expected) in [
            (Value::string("name".into()), "name"),
            (Value::number(12.5), "12.5"),
            (Value::bigint(42.into()), "42"),
            (Value::boolean(true), "true"),
            (Value::boolean(false), "false"),
            (Value::null(), "null"),
            (Value::undefined(), "undefined"),
        ] {
            let Ok(PropertyKey::String(actual)) = try_to_property_key_without_coercion(value)
            else {
                panic!("expected a string property key");
            };
            assert_eq!(actual, expected);
        }

        let lone = JsString::from_code_unit(0xD800);
        let Ok(PropertyKey::String(actual)) =
            try_to_property_key_without_coercion(Value::string(lone.clone()))
        else {
            panic!("expected lone-surrogate string key");
        };
        assert!(JsString::ptr_eq(&actual, &lone));
    }

    #[test]
    fn ordinary_objects_still_require_observable_coercion() {
        let domain = crate::property::atom::AtomDomain::new();
        let object = ObjectRef::new(HashMap::new(), &domain);
        let Err(returned) = try_to_property_key_without_coercion(Value::object(object.clone()))
        else {
            panic!("expected the object coercion path");
        };
        let Some(returned) = returned.into_object() else {
            panic!("expected an object value");
        };
        assert!(object.ptr_eq(&returned));
    }
}
