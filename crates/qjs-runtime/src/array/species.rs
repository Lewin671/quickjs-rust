use crate::{
    ArrayRef, PropertyKey, RuntimeError, Value, construct_function, ensure_constructor,
    property_value, property_value_key, symbol,
};

const MAX_ARRAY_LENGTH: usize = u32::MAX as usize;

pub(super) fn array_species_create(
    receiver: Value,
    length: usize,
    method: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_array_species_receiver(&receiver)? {
        return default_array_species_create(length, env);
    }
    if let crate::ValueView::Array(array) = (receiver).view()
        && species_is_intrinsic_array(array, env)
    {
        return default_array_species_create(length, env);
    }

    let mut constructor = property_value(receiver, "constructor", env)?;
    if ensure_constructor(&constructor).is_ok() {
        let realm_c = crate::property::get_function_realm(&constructor, env)?;
        if !std::rc::Rc::ptr_eq(&realm_c, env.realm())
            && matches!(
                (constructor).view(),
                crate::ValueView::Function(function)
                    if function.native == Some(crate::NativeFunction::Array)
                        && function.bound.is_none()
                        && std::rc::Rc::ptr_eq(function.creation_realm(), &realm_c)
            )
        {
            constructor = Value::undefined();
        }
    }
    if is_object_like(&constructor) {
        if let Some(species_symbol) = symbol::species_symbol(env) {
            constructor =
                property_value_key(constructor, &PropertyKey::Symbol(species_symbol), env)?;
        }
        if matches!(constructor.view(), crate::ValueView::Null) {
            constructor = Value::undefined();
        }
    }
    if matches!(constructor.view(), crate::ValueView::Undefined) {
        return default_array_species_create(length, env);
    }
    ensure_constructor(&constructor).map_err(|_| RuntimeError {
        thrown: None,
        message: format!("TypeError: Array.prototype.{method} constructor is not a constructor"),
    })?;
    construct_function(
        constructor.clone(),
        constructor,
        vec![Value::number(length as f64)],
        env,
    )
}

/// Whether ArraySpeciesCreate on `array` is observably `new Array(length)`
/// without running anything: no own property (so no own `constructor`), the
/// realm's Array.prototype, whose own `constructor` is the intrinsic Array,
/// whose own `@@species` is the intrinsic getter returning Array itself.
/// Constructing the intrinsic with a length makes the same fresh array the
/// default creation does. Anything else takes the observable lookups.
pub(super) fn species_is_intrinsic_array(
    array: &ArrayRef,
    env: &crate::context::Context<'_>,
) -> bool {
    species_is_intrinsic_array_with_species(array, env.realm(), || symbol::species_symbol(env))
}

pub(crate) fn species_is_intrinsic_array_in_realm(
    array: &ArrayRef,
    realm: &crate::function::Realm,
) -> bool {
    species_is_intrinsic_array_with_species(array, realm, || symbol::species_symbol_in_realm(realm))
}

fn species_is_intrinsic_array_with_species(
    array: &ArrayRef,
    realm: &crate::function::Realm,
    lookup_species: impl FnOnce() -> Option<crate::ObjectRef>,
) -> bool {
    if !array.has_no_own_named_properties() {
        return false;
    }
    let Some(prototype) = realm.array_prototype_ref() else {
        return false;
    };
    if !array.uses_prototype_object(prototype) {
        return false;
    }
    if let Some(pristine) = realm.array_species_pristine_cached() {
        return pristine;
    }
    let is_pristine = (|| {
        let crate::value::OwnDataPropertyRead::Data(constructor) =
            prototype.own_data_property_read("constructor")
        else {
            return false;
        };
        let Some(constructor) = constructor.into_function() else {
            return false;
        };
        if constructor.native != Some(crate::NativeFunction::Array)
            || constructor.bound.is_some()
            || !std::rc::Rc::ptr_eq(constructor.creation_realm(), realm)
        {
            return false;
        }
        let Some(species) = lookup_species() else {
            return false;
        };
        constructor
            .own_symbol_property(&species)
            .is_some_and(|property| {
                matches!(
                    property.getter().as_ref().map(|v| v.view()),
                    Some(crate::ValueView::Function(getter))
                        if getter.native == Some(crate::NativeFunction::SpeciesGetter)
                            && getter.bound.is_none()
                )
            })
    })();
    if !realm.array_species_pristine_is_unstable() {
        realm.rearm_array_species_pristine(prototype, is_pristine);
    }
    is_pristine
}

fn default_array_species_create(
    length: usize,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if length > MAX_ARRAY_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    Ok(Value::array(ArrayRef::new_with_length(env.realm(), length)))
}

pub(super) fn validate_array_species_constructor(
    receiver: Value,
    method: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let crate::ValueView::Array(array) = (receiver).view() else {
        return Ok(());
    };
    if species_is_intrinsic_array(array, env) {
        return Ok(());
    }

    match (property_value(receiver, "constructor", env)?).into_owned() {
        crate::ValueOwned::Undefined
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Object(_) => Ok(()),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!(
                "TypeError: Array.prototype.{method} constructor is not a constructor"
            ),
        }),
    }
}

pub(super) fn create_index_data_property_or_throw(
    target: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if crate::property::create_index_data_property(target, index, value, env)? {
        return Ok(());
    }
    Err(RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.concat cannot create result property".to_owned(),
    })
}

pub(super) fn set_array_like_length(
    target: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    super::mutation::set_array_like_property_with_error(
        target,
        "length".to_owned(),
        Value::number(length as f64),
        env,
        || RuntimeError {
            thrown: None,
            message: "TypeError: Array.prototype.concat cannot set result length".to_owned(),
        },
    )
}

fn is_array_species_receiver(value: &Value) -> Result<bool, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Array(_)) {
        return Ok(true);
    }
    match value.view() {
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(proxy),
        _ => Ok(false),
    }
}

fn is_object_like(value: &Value) -> bool {
    if matches!(value.view(), crate::ValueView::Object(object) if symbol::is_symbol_primitive(object))
    {
        return false;
    }
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    ) || matches!(value.view(), crate::ValueView::Proxy(_))
}
