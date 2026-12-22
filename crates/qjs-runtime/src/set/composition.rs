use crate::{
    MapRef, RuntimeError, SetRef, Value, call_function, is_truthy, property_value,
    to_number_with_env,
};

pub(super) enum SetRecord {
    Set(SetRef),
    Map(MapRef),
    SetLike {
        object: Box<Value>,
        size: f64,
        has: Box<Value>,
        keys: Box<Value>,
    },
}

impl SetRecord {
    pub(super) fn from_arguments(
        argument_values: &[Value],
        env: &mut crate::context::Context<'_>,
    ) -> Result<Self, RuntimeError> {
        match argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined())
            .into_owned()
        {
            crate::ValueOwned::Set(set) => Ok(Self::Set(set)),
            crate::ValueOwned::Map(map) => Ok(Self::Map(map)),
            crate::ValueOwned::Object(object) => {
                Self::from_set_like_object(Value::object(object), env)
            }
            crate::ValueOwned::Array(array) => Self::from_set_like_object(Value::array(array), env),
            value => {
                let value = value.into_value();
                Err(RuntimeError {
                    thrown: None,
                    message: format!(
                        "TypeError: Set composition argument must be set-like: {value:?}"
                    ),
                })
            }
        }
    }

    pub(super) fn has(
        &self,
        value: &Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<bool, RuntimeError> {
        match self {
            Self::Set(set) => Ok(set.has(value)),
            Self::Map(map) => Ok(map.has(value)),
            Self::SetLike { object, has, .. } => {
                let result = call_function(
                    (**has).clone(),
                    (**object).clone(),
                    vec![value.clone()],
                    env,
                    false,
                )?;
                Ok(is_truthy(&result))
            }
        }
    }

    pub(super) fn keys(
        &self,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Vec<Value>, RuntimeError> {
        match self {
            Self::Set(set) => Ok(set.values()),
            Self::Map(map) => Ok(map.entries().into_iter().map(|(key, _)| key).collect()),
            Self::SetLike { object, keys, .. } => {
                let keys = KeysIterator::open(keys, object, env)?;
                let mut values = Vec::new();
                while let Some(value) = keys.step(env)? {
                    values.push(value);
                }
                Ok(values)
            }
        }
    }

    pub(super) fn has_any_in_set(
        &self,
        set: &SetRef,
        env: &mut crate::context::Context<'_>,
    ) -> Result<bool, RuntimeError> {
        match self {
            Self::Set(other) => Ok(other.values().into_iter().any(|value| set.has(&value))),
            Self::Map(map) => Ok(map.entries().into_iter().any(|(key, _)| set.has(&key))),
            Self::SetLike { object, keys, .. } => {
                let keys = KeysIterator::open(keys, object, env)?;
                while let Some(value) = keys.step(env)? {
                    if set.has(&value) {
                        keys.close(env)?;
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }

    pub(super) fn all_in_set(
        &self,
        set: &SetRef,
        env: &mut crate::context::Context<'_>,
    ) -> Result<bool, RuntimeError> {
        match self {
            Self::Set(other) => Ok(other.values().into_iter().all(|value| set.has(&value))),
            Self::Map(map) => Ok(map.entries().into_iter().all(|(key, _)| set.has(&key))),
            Self::SetLike { object, keys, .. } => {
                let keys = KeysIterator::open(keys, object, env)?;
                while let Some(value) = keys.step(env)? {
                    if !set.has(&value) {
                        keys.close(env)?;
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    pub(super) fn size(&self) -> f64 {
        match self {
            Self::Set(set) => set.len() as f64,
            Self::Map(map) => map.len() as f64,
            Self::SetLike { size, .. } => *size,
        }
    }

    fn from_set_like_object(
        object: Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Self, RuntimeError> {
        let size = set_record_size(property_value(object.clone(), "size", env)?, env)?;
        let has = property_value(object.clone(), "has", env)?;
        if !crate::function::is_callable_value(&has) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Set-like has must be callable".to_owned(),
            });
        }
        let keys = property_value(object.clone(), "keys", env)?;
        if !crate::function::is_callable_value(&keys) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Set-like keys must be callable".to_owned(),
            });
        }
        Ok(Self::SetLike {
            object: Box::new(object),
            size,
            has: Box::new(has),
            keys: Box::new(keys),
        })
    }
}

/// The iterator record of a set-like object's `keys()`.
struct KeysIterator {
    iterator: Value,
    next: Value,
}

impl KeysIterator {
    fn open(
        keys: &Value,
        object: &Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Self, RuntimeError> {
        let iterator = call_function(keys.clone(), object.clone(), Vec::new(), env, false)?;
        require_object(&iterator, "Set-like keys result")?;
        let next = property_value(iterator.clone(), "next", env)?;
        Ok(Self { iterator, next })
    }

    /// The next key, or `None` once the iterator reports that it is done.
    fn step(&self, env: &mut crate::context::Context<'_>) -> Result<Option<Value>, RuntimeError> {
        if !crate::function::is_callable_value(&self.next) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Set-like keys next must be callable".to_owned(),
            });
        }
        let step = call_function(
            self.next.clone(),
            self.iterator.clone(),
            Vec::new(),
            env,
            false,
        )?;
        require_object(&step, "iterator result")?;
        if is_truthy(&property_value(step.clone(), "done", env)?) {
            return Ok(None);
        }
        property_value(step, "value", env).map(Some)
    }

    /// `IteratorClose` with a normal completion.
    fn close(self, env: &mut crate::context::Context<'_>) -> Result<(), RuntimeError> {
        let method = property_value(self.iterator.clone(), "return", env)?;
        if matches!(
            method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            return Ok(());
        }
        if !crate::function::is_callable_value(&method) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: iterator return must be callable".to_owned(),
            });
        }
        let result = call_function(method, self.iterator, Vec::new(), env, false)?;
        require_object(&result, "iterator return result")
    }
}

fn require_object(value: &Value, what: &str) -> Result<(), RuntimeError> {
    if value.is_object() {
        return Ok(());
    }
    Err(RuntimeError {
        thrown: None,
        message: format!("TypeError: {what} must be an object"),
    })
}

fn set_record_size(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    let size = to_number_with_env(value, env)?;
    if size.is_nan() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Set-like size must not be NaN".to_owned(),
        });
    }
    let integer_size = if size.is_finite() { size.trunc() } else { size };
    if integer_size < 0.0 {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: Set-like size must be non-negative".to_owned(),
        });
    }
    Ok(integer_size)
}
