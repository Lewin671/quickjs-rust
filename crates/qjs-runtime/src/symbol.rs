use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, to_js_string_with_env,
};

const WELL_KNOWN_SYMBOL_NAMES: &[&str] = &[
    "asyncDispose",
    "asyncIterator",
    "dispose",
    "hasInstance",
    "isConcatSpreadable",
    "iterator",
    "match",
    "matchAll",
    "replace",
    "search",
    "species",
    "split",
    "toPrimitive",
    "toStringTag",
    "unscopables",
];

pub(crate) fn install_symbol(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let symbol_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    env.realm().initialize_other_primitive_prototype(
        crate::context::PrimitiveIntrinsic::Symbol,
        symbol_prototype.clone(),
    );
    symbol_prototype.set_to_string_tag("Symbol");

    let symbol_function =
        Function::new_native(Some("Symbol"), 0, NativeFunction::Symbol, true, env.realm());
    let symbols = install_well_known_symbols(&symbol_function, env.realm().atoms());
    env.realm().initialize_well_known_symbols(symbols);
    install_function_has_instance(env, &symbol_function);
    if let Some(to_string_tag) = well_known_symbol_from_function(&symbol_function, "toStringTag") {
        define_to_string_tag_property(&symbol_prototype, to_string_tag, "Symbol");
    }
    if let Some(to_primitive) = well_known_symbol_from_function(&symbol_function, "toPrimitive") {
        symbol_prototype.define_symbol_property(
            to_primitive,
            Property::data(
                Value::function(Function::new_native(
                    Some("[Symbol.toPrimitive]"),
                    1,
                    NativeFunction::SymbolPrototypeToPrimitive,
                    false,
                    env.realm(),
                )),
                false,
                false,
                true,
            ),
        );
    }
    symbol_function.define_property(
        "for".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("for"),
            1,
            NativeFunction::SymbolFor,
            false,
            env.realm(),
        ))),
    );
    symbol_function.define_property(
        "keyFor".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("keyFor"),
            1,
            NativeFunction::SymbolKeyFor,
            false,
            env.realm(),
        ))),
    );
    symbol_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(symbol_function.clone()),
    );
    symbol_prototype.define_non_enumerable(
        "toString".to_owned(),
        Value::function(Function::new_native(
            Some("toString"),
            0,
            NativeFunction::SymbolPrototypeToString,
            false,
            env.realm(),
        )),
    );
    symbol_prototype.define_non_enumerable(
        "valueOf".to_owned(),
        Value::function(Function::new_native(
            Some("valueOf"),
            0,
            NativeFunction::SymbolPrototypeValueOf,
            false,
            env.realm(),
        )),
    );
    symbol_prototype.define_property(
        "description".to_owned(),
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get description"),
                0,
                NativeFunction::SymbolPrototypeDescription,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );
    symbol_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(symbol_prototype)),
    );

    let symbol_value = Value::function(symbol_function);
    env.insert_realm("Symbol".to_owned(), symbol_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Symbol".to_owned(), symbol_value);
    }
}

fn install_well_known_symbols(
    symbol_function: &Function,
    domain: &crate::property::atom::AtomDomain,
) -> Vec<ObjectRef> {
    let symbols = domain
        .shared_well_known_symbols(WELL_KNOWN_SYMBOL_NAMES.len())
        .unwrap_or_else(|| {
            let fresh: Vec<ObjectRef> = WELL_KNOWN_SYMBOL_NAMES
                .iter()
                .map(|name| symbol_object(None, Some(format!("Symbol.{name}").into()), domain))
                .collect();
            domain.set_shared_well_known_symbols(&fresh);
            fresh
        });
    for (name, symbol) in WELL_KNOWN_SYMBOL_NAMES.iter().zip(&symbols) {
        symbol_function.define_property(
            (*name).to_owned(),
            Property::data(Value::object(symbol.clone()), false, false, false),
        );
    }
    symbols
}

pub(crate) fn native_symbol(
    _function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if is_construct {
        return Err(RuntimeError {
            message: "TypeError: Symbol is not a constructor".to_owned(),
            thrown: None,
        });
    }

    let description = match argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Undefined => None,
        value => {
            let value = value.into_value();
            Some(to_js_string_with_env(value, env)?)
        }
    };
    Ok(Value::object(symbol_object(
        None,
        description,
        env.realm().atoms(),
    )))
}

pub(crate) fn native_symbol_for(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let key = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let registry = symbol_registry(env);
    if let Some(property) = registry.own_property_js(&key) {
        return Ok(property.value);
    }

    let symbol = Value::object(symbol_object(None, Some(key.clone()), env.realm().atoms()));
    registry.define_js_property(&key, Property::non_enumerable(symbol.clone()));
    Ok(symbol)
}

pub(crate) fn native_symbol_key_for(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let crate::ValueOwned::Object(target_object) = target.into_owned() else {
        return Err(symbol_method_error());
    };
    if !is_symbol_primitive(&target_object) {
        return Err(symbol_method_error());
    }

    let registry = symbol_registry(env);
    for key in registry.own_property_names() {
        if matches!(
            registry.own_property_js(&key).map(|property| property.value).as_ref().map(|v| v.view()),
            Some(crate::ValueView::Object(symbol)) if symbol.ptr_eq(&target_object)
        ) {
            return Ok(Value::string(key));
        }
    }
    Ok(Value::undefined())
}

pub(crate) fn is_symbol_object(object: &ObjectRef) -> bool {
    object.is_symbol_object()
}

pub(crate) fn is_symbol_primitive(object: &ObjectRef) -> bool {
    object.is_symbol_primitive()
}

pub(crate) fn is_registered_symbol(object: &ObjectRef, env: &crate::context::Context<'_>) -> bool {
    let registry = env
        .realm()
        .atoms()
        .shared_symbol_registry()
        .or_else(|| env.realm().symbol_registry());
    let Some(registry) = registry else {
        return false;
    };
    registry.own_property_names().into_iter().any(|key| {
        matches!(
            registry.own_property_js(&key).map(|property| property.value).as_ref().map(|v| v.view()),
            Some(crate::ValueView::Object(symbol)) if symbol.ptr_eq(object)
        )
    })
}

pub(crate) fn boxed_symbol(object: &ObjectRef, env: &crate::context::Context<'_>) -> Value {
    let boxed =
        ObjectRef::with_prototype(HashMap::new(), symbol_prototype(env), env.realm().atoms());
    boxed.mark_symbol_boxed();
    boxed.set_symbol_slots(object.symbol_description(), Some(object.clone()));
    Value::object(boxed)
}

pub(crate) fn symbol_descriptive_string(object: &ObjectRef) -> crate::JsString {
    symbol_description_string(symbol_description(object))
}

pub(crate) fn symbol_function_name_description(object: &ObjectRef) -> Option<crate::JsString> {
    match symbol_description(object).into_owned() {
        crate::ValueOwned::String(description) => Some(description),
        _ => None,
    }
}

pub(crate) fn realm_to_string_tag_symbol(realm: &crate::function::Realm) -> Option<ObjectRef> {
    let index = WELL_KNOWN_SYMBOL_NAMES
        .iter()
        .position(|name| *name == "toStringTag")?;
    realm.well_known_symbol(index)
}

pub(crate) const HAS_INSTANCE_SYMBOL_INDEX: usize = 3;
const _: () = {
    let name = WELL_KNOWN_SYMBOL_NAMES[HAS_INSTANCE_SYMBOL_INDEX].as_bytes();
    assert!(name.len() == 11 && name[0] == b'h' && name[10] == b'e');
};

pub(crate) fn realm_has_instance_symbol(realm: &crate::function::Realm) -> Option<ObjectRef> {
    realm.well_known_symbol(HAS_INSTANCE_SYMBOL_INDEX)
}

#[inline(always)]
pub(crate) fn realm_has_instance_symbol_ref(
    realm: &crate::context::RealmState,
) -> Option<&ObjectRef> {
    realm.well_known_symbol_ref(HAS_INSTANCE_SYMBOL_INDEX)
}

pub(crate) fn to_string_tag_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "toStringTag")
}

pub(crate) fn iterator_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "iterator")
}

pub(crate) const ITERATOR_SYMBOL_INDEX: usize = 5;
const _: () = {
    let name = WELL_KNOWN_SYMBOL_NAMES[ITERATOR_SYMBOL_INDEX].as_bytes();
    assert!(name.len() == 8 && name[0] == b'i' && name[7] == b'r');
};

pub(crate) fn async_iterator_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "asyncIterator")
}

pub(crate) fn dispose_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "dispose")
}

pub(crate) fn async_dispose_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "asyncDispose")
}

pub(crate) fn to_primitive_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "toPrimitive")
}

pub(crate) fn has_instance_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "hasInstance")
}

pub(crate) fn is_concat_spreadable_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "isConcatSpreadable")
}

pub(crate) fn match_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "match")
}

pub(crate) fn match_all_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "matchAll")
}

pub(crate) fn replace_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "replace")
}

pub(crate) fn search_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "search")
}

pub(crate) fn species_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "species")
}

#[inline]
pub(crate) fn species_symbol_in_realm(realm: &crate::function::Realm) -> Option<ObjectRef> {
    let index = WELL_KNOWN_SYMBOL_NAMES
        .iter()
        .position(|candidate| *candidate == "species")?;
    realm.well_known_symbol(index)
}

pub(crate) fn split_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "split")
}

pub(crate) fn unscopables_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    well_known_symbol(env, "unscopables")
}

/// A well-known symbol is a realm intrinsic, fixed when the realm installs
/// `Symbol`: it is read from the realm's table rather than through the
/// current `Symbol` binding, which user code may rebind.
fn well_known_symbol(env: &crate::context::Context<'_>, name: &str) -> Option<ObjectRef> {
    let index = WELL_KNOWN_SYMBOL_NAMES
        .iter()
        .position(|candidate| *candidate == name)?;
    env.realm().well_known_symbol(index)
}

fn well_known_symbol_from_function(symbol_function: &Function, name: &str) -> Option<ObjectRef> {
    symbol_function
        .own_property(name)
        .and_then(|property| property.value.into_object())
}

fn install_function_has_instance(env: &crate::context::Context<'_>, symbol_function: &Function) {
    let Some(symbol) = well_known_symbol_from_function(symbol_function, "hasInstance") else {
        return;
    };
    let Some(prototype) = crate::function_intrinsic_prototype_slot(env) else {
        return;
    };
    let property = Property::data(
        Value::function(Function::new_native(
            Some("[Symbol.hasInstance]"),
            1,
            NativeFunction::FunctionPrototypeHasInstance,
            false,
            env.realm(),
        )),
        false,
        false,
        false,
    );
    match prototype {
        crate::Prototype::Object(prototype) => prototype.define_symbol_property(symbol, property),
        crate::Prototype::Array(prototype) => {
            prototype.array().define_symbol_property(symbol, property);
        }
        crate::Prototype::Function(prototype) => {
            prototype.define_symbol_property(symbol, property);
        }
        crate::Prototype::Proxy(_) => {}

        crate::Prototype::Map(_carrier) => {
            let prototype = _carrier.object();
            prototype.define_symbol_property(symbol, property)
        }

        crate::Prototype::Set(_carrier) => {
            let prototype = _carrier.object();
            prototype.define_symbol_property(symbol, property)
        }
    }
}

pub(crate) fn define_well_known_iterator_alias(
    env: &crate::context::Context<'_>,
    object: &ObjectRef,
    method_name: &str,
) {
    let Some(symbol) = iterator_symbol(env) else {
        return;
    };
    let Some(property) = object.own_property(method_name) else {
        return;
    };
    object.define_symbol_property(symbol, Property::non_enumerable(property.value));
}

pub(crate) fn define_species_accessor(env: &crate::context::Context<'_>, function: &Function) {
    let Some(symbol) = species_symbol(env) else {
        return;
    };
    function.define_symbol_property(
        symbol,
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get [Symbol.species]"),
                0,
                NativeFunction::SpeciesGetter,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );
}

pub(crate) fn define_well_known_to_string_tag(
    env: &crate::context::Context<'_>,
    object: &ObjectRef,
    tag: &str,
) {
    if let Some(symbol) = to_string_tag_symbol(env) {
        define_to_string_tag_property(object, symbol, tag);
    }
}

fn define_to_string_tag_property(object: &ObjectRef, symbol: ObjectRef, tag: &str) {
    object.define_symbol_property(
        symbol,
        Property::data(Value::string(tag.to_owned().into()), false, false, true),
    );
}

pub(crate) fn native_symbol_prototype_description(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    this_symbol_description(this_value)
}

pub(crate) fn native_symbol_prototype_to_primitive(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.into_owned() else {
        return Err(symbol_method_error());
    };
    symbol_primitive_value(&object).ok_or_else(symbol_method_error)
}

pub(crate) fn native_symbol_prototype_to_string(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::string(symbol_description_string(
        this_symbol_description(this_value)?,
    )))
}

pub(crate) fn native_symbol_prototype_value_of(this_value: Value) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.into_owned() else {
        return Err(symbol_method_error());
    };
    symbol_primitive_value(&object).ok_or_else(symbol_method_error)
}

fn this_symbol_description(this_value: Value) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.into_owned() else {
        return Err(symbol_method_error());
    };
    if !is_symbol_object(&object) {
        return Err(symbol_method_error());
    }
    Ok(symbol_description(&object))
}

fn symbol_description(object: &ObjectRef) -> Value {
    object
        .symbol_description()
        .map_or(Value::undefined(), Value::string)
}

fn symbol_primitive_value(object: &ObjectRef) -> Option<Value> {
    if !is_symbol_object(object) {
        return None;
    }
    if is_symbol_primitive(object) {
        return Some(Value::object(object.clone()));
    }
    object
        .symbol_wrapped()
        .filter(is_symbol_primitive)
        .map(Value::object)
}

fn symbol_description_string(description: Value) -> crate::JsString {
    match description.into_owned() {
        crate::ValueOwned::String(description) => {
            let mut builder =
                crate::value::JsStringBuilder::with_capacity(8 + description.len_units());
            builder.push_str("Symbol(");
            builder.push_js_string(&description);
            builder.push_ascii_byte(b')');
            builder.finish()
        }
        _ => crate::JsString::from("Symbol()"),
    }
}

fn symbol_method_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "Symbol.prototype method called on non-symbol".to_owned(),
    }
}

fn symbol_object(
    prototype: Option<ObjectRef>,
    description: Option<crate::JsString>,
    domain: &crate::property::atom::AtomDomain,
) -> ObjectRef {
    let object = ObjectRef::with_prototype(HashMap::new(), prototype, domain);
    object.mark_symbol_primitive();
    object.set_symbol_slots(description, None);
    object
}

fn symbol_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.primitive_prototype("Symbol")
}

fn symbol_registry(env: &mut crate::context::Context<'_>) -> ObjectRef {
    env.realm().get_or_init_symbol_registry(|| {
        env.realm()
            .atoms()
            .shared_symbol_registry()
            .unwrap_or_else(|| {
                let fresh = ObjectRef::new(HashMap::new(), env.realm().atoms());
                env.realm().atoms().set_shared_symbol_registry(&fresh);
                fresh
            })
    })
}
