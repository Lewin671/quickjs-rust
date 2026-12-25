use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, to_js_string_with_env,
};

const SYMBOL_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("for", 1, NativeFunction::SymbolFor),
    BuiltinMethod::new("keyFor", 1, NativeFunction::SymbolKeyFor),
];

const WELL_KNOWN_SYMBOLS: &[(&str, &str)] = &[
    ("asyncDispose", "Symbol.asyncDispose"),
    ("asyncIterator", "Symbol.asyncIterator"),
    ("dispose", "Symbol.dispose"),
    ("hasInstance", "Symbol.hasInstance"),
    ("isConcatSpreadable", "Symbol.isConcatSpreadable"),
    ("iterator", "Symbol.iterator"),
    ("match", "Symbol.match"),
    ("matchAll", "Symbol.matchAll"),
    ("replace", "Symbol.replace"),
    ("search", "Symbol.search"),
    ("species", "Symbol.species"),
    ("split", "Symbol.split"),
    ("toPrimitive", "Symbol.toPrimitive"),
    ("toStringTag", "Symbol.toStringTag"),
    ("unscopables", "Symbol.unscopables"),
];

const ASYNC_DISPOSE_SYMBOL_INDEX: usize = 0;
const ASYNC_ITERATOR_SYMBOL_INDEX: usize = 1;
const DISPOSE_SYMBOL_INDEX: usize = 2;
pub(crate) const HAS_INSTANCE_SYMBOL_INDEX: usize = 3;
const IS_CONCAT_SPREADABLE_SYMBOL_INDEX: usize = 4;
pub(crate) const ITERATOR_SYMBOL_INDEX: usize = 5;
const MATCH_SYMBOL_INDEX: usize = 6;
const MATCH_ALL_SYMBOL_INDEX: usize = 7;
const REPLACE_SYMBOL_INDEX: usize = 8;
const SEARCH_SYMBOL_INDEX: usize = 9;
const SPECIES_SYMBOL_INDEX: usize = 10;
const SPLIT_SYMBOL_INDEX: usize = 11;
const TO_PRIMITIVE_SYMBOL_INDEX: usize = 12;
const TO_STRING_TAG_SYMBOL_INDEX: usize = 13;
const UNSCOPABLES_SYMBOL_INDEX: usize = 14;

#[cold]
#[inline(never)]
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

    let symbol_function = Function::new_native_constructor_with_prototype(
        "Symbol",
        0,
        NativeFunction::Symbol,
        Property::fixed_non_enumerable(Value::object(symbol_prototype.clone())),
        env.realm(),
    );
    let symbols = shared_well_known_symbols(env.realm().atoms());
    let well_known_entries = build_well_known_entries(WELL_KNOWN_SYMBOLS, &symbols);
    install_function_methods_with_extras(
        &symbol_function,
        well_known_entries,
        SYMBOL_STATIC_METHODS,
        Vec::new(),
        env.realm(),
    );
    env.realm().initialize_well_known_symbols(symbols.clone());
    install_function_has_instance(env, symbols[HAS_INSTANCE_SYMBOL_INDEX].clone());
    define_to_string_tag_property(
        &symbol_prototype,
        symbols[TO_STRING_TAG_SYMBOL_INDEX].clone(),
        "Symbol",
    );
    symbol_prototype.define_symbol_property(
        symbols[TO_PRIMITIVE_SYMBOL_INDEX].clone(),
        Property::data(
            Value::function(Function::new_native_static(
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
    symbol_prototype.define_builtin_properties(vec![
        (
            "constructor",
            Property::non_enumerable(Value::function(symbol_function.clone())),
        ),
        (
            "toString",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("toString"),
                0,
                NativeFunction::SymbolPrototypeToString,
                false,
                env.realm(),
            ))),
        ),
        (
            "valueOf",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("valueOf"),
                0,
                NativeFunction::SymbolPrototypeValueOf,
                false,
                env.realm(),
            ))),
        ),
        (
            "description",
            Property::accessor(
                Some(Value::function(Function::new_native_static(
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
        ),
    ]);

    install_global_binding(env, global_this, "Symbol", Value::function(symbol_function));
}

#[cold]
#[inline(never)]
fn build_well_known_entries(
    specs: &[(&'static str, &'static str)],
    symbols: &[ObjectRef],
) -> Vec<(&'static str, Property)> {
    specs
        .iter()
        .zip(symbols)
        .map(|(&(name, _), symbol)| {
            (
                name,
                Property::data(Value::object(symbol.clone()), false, false, false),
            )
        })
        .collect()
}

#[cold]
#[inline(never)]
fn shared_well_known_symbols(domain: &crate::property::atom::AtomDomain) -> Vec<ObjectRef> {
    domain
        .shared_well_known_symbols(WELL_KNOWN_SYMBOLS.len())
        .unwrap_or_else(|| {
            let fresh: Vec<ObjectRef> = WELL_KNOWN_SYMBOLS
                .iter()
                .map(|&(_, desc)| symbol_object(None, Some(desc.into()), domain))
                .collect();
            domain.set_shared_well_known_symbols(&fresh);
            fresh
        })
}

pub(crate) fn native_symbol(
    _function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if is_construct {
        return Err(RuntimeError::type_error("Symbol is not a constructor"));
    }

    let description = match crate::conversion::arg(argument_values, 0).into_owned() {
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
    let key = to_js_string_with_env(crate::conversion::arg(argument_values, 0), env)?;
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
    let target = crate::conversion::arg(argument_values, 0);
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
    realm.well_known_symbol(TO_STRING_TAG_SYMBOL_INDEX)
}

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
    env.realm().well_known_symbol(TO_STRING_TAG_SYMBOL_INDEX)
}

pub(crate) fn iterator_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(ITERATOR_SYMBOL_INDEX)
}

pub(crate) fn async_iterator_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(ASYNC_ITERATOR_SYMBOL_INDEX)
}

pub(crate) fn dispose_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(DISPOSE_SYMBOL_INDEX)
}

pub(crate) fn async_dispose_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(ASYNC_DISPOSE_SYMBOL_INDEX)
}

pub(crate) fn to_primitive_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(TO_PRIMITIVE_SYMBOL_INDEX)
}

pub(crate) fn has_instance_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(HAS_INSTANCE_SYMBOL_INDEX)
}

pub(crate) fn is_concat_spreadable_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .well_known_symbol(IS_CONCAT_SPREADABLE_SYMBOL_INDEX)
}

pub(crate) fn match_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(MATCH_SYMBOL_INDEX)
}

pub(crate) fn match_all_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(MATCH_ALL_SYMBOL_INDEX)
}

pub(crate) fn replace_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(REPLACE_SYMBOL_INDEX)
}

pub(crate) fn search_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(SEARCH_SYMBOL_INDEX)
}

pub(crate) fn species_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(SPECIES_SYMBOL_INDEX)
}

#[inline]
pub(crate) fn species_symbol_in_realm(realm: &crate::function::Realm) -> Option<ObjectRef> {
    realm.well_known_symbol(SPECIES_SYMBOL_INDEX)
}

pub(crate) fn split_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(SPLIT_SYMBOL_INDEX)
}

pub(crate) fn unscopables_symbol(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().well_known_symbol(UNSCOPABLES_SYMBOL_INDEX)
}

#[cold]
#[inline(never)]
fn install_function_has_instance(env: &crate::context::Context<'_>, symbol: ObjectRef) {
    let Some(prototype) = crate::function_intrinsic_prototype_slot(env) else {
        return;
    };
    let property = Property::data(
        Value::function(Function::new_native_static(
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

#[cold]
#[inline(never)]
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

#[cold]
#[inline(never)]
pub(crate) fn define_species_accessor(env: &crate::context::Context<'_>, function: &Function) {
    let Some(symbol) = species_symbol(env) else {
        return;
    };
    function.define_symbol_property(
        symbol,
        Property::accessor(
            Some(Value::function(Function::new_native_static(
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

#[cold]
#[inline(never)]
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
    RuntimeError::msg("Symbol.prototype method called on non-symbol")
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
