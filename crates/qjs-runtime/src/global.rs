//! Global-object setup and the global functions: `eval`, the URI and
//! `escape` families, `isFinite`/`isNaN`, `print`, and the native Test262
//! harness helpers.

use qjs_parser::{EvalParseContext, ParseMode, ParseOptions, parse_with_options};
use std::fmt::Write as _;
use std::{collections::HashSet, rc::Rc};

use crate::value::{JsStringBuilder, StringUnits};
use crate::{
    ArrayRef, Function, GLOBAL_THIS_BINDING, JsString, NativeFunction, ObjectRef, Property,
    RuntimeError, Value,
    bytecode::{direct_eval_bytecode_is_cacheable, eval_bytecode_with_env},
    function_delete_own_js_property, function_own_js_property_descriptor,
    object::define_property_on_value_key,
    to_js_string_with_env, to_length_with_env, to_number_with_env,
};
use crate::{PropertyKey, property_value, property_value_key};

mod scoped_eval;
mod uri;
use uri::{UriDecodeKind, UriEncodeKind, decode_uri, encode_uri};

pub(super) fn install_globals(env: &mut crate::context::Context<'_>, global_this: &Value) {
    env.insert_realm("NaN".to_owned(), Value::number(f64::NAN));
    env.insert_realm("Infinity".to_owned(), Value::number(f64::INFINITY));
    env.insert_realm("undefined".to_owned(), Value::undefined());
    env.insert_realm("globalThis".to_owned(), global_this.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_property(
            "NaN".to_owned(),
            Property::data(Value::number(f64::NAN), false, false, false),
        );
        global_object.define_property(
            "Infinity".to_owned(),
            Property::data(Value::number(f64::INFINITY), false, false, false),
        );
        global_object.define_property(
            "undefined".to_owned(),
            Property::data(Value::undefined(), false, false, false),
        );
        global_object.define_property(
            "globalThis".to_owned(),
            Property::data(global_this.clone(), false, true, true),
        );
    }

    define_global_function(
        env,
        global_this,
        "isFinite",
        1,
        NativeFunction::GlobalIsFinite,
    );
    define_global_function(env, global_this, "isNaN", 1, NativeFunction::GlobalIsNaN);
    define_global_function(env, global_this, "decodeURI", 1, NativeFunction::DecodeUri);
    define_global_function(
        env,
        global_this,
        "decodeURIComponent",
        1,
        NativeFunction::DecodeUriComponent,
    );
    define_global_function(env, global_this, "encodeURI", 1, NativeFunction::EncodeUri);
    define_global_function(
        env,
        global_this,
        "encodeURIComponent",
        1,
        NativeFunction::EncodeUriComponent,
    );
    define_global_function(env, global_this, "eval", 1, NativeFunction::Eval);
    define_global_function(env, global_this, "print", 1, NativeFunction::Print);
    define_global_function(env, global_this, "escape", 1, NativeFunction::Escape);
    define_global_function(env, global_this, "unescape", 1, NativeFunction::Unescape);
}

/// Installs the non-standard `__quickjsRust*` Test262 host hooks on `global_this`.
///
/// Production realms never call this; only the Test262 harness (`--test262-host`
/// or [`crate::Realm::install_test262_host`]) opts into these bindings.
pub(crate) fn install_test262_host(env: &mut crate::context::Context<'_>, global_this: &Value) {
    define_is_html_dda(env, global_this);
    define_global_function(
        env,
        global_this,
        "__quickjsRustDetachArrayBuffer",
        1,
        NativeFunction::DetachArrayBuffer,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustEvalScript",
        1,
        NativeFunction::EvalScript,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustCreateRealm",
        0,
        NativeFunction::Test262CreateRealm,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustGc",
        0,
        NativeFunction::Test262Gc,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustAssertSameValue",
        3,
        NativeFunction::Test262AssertSameValue,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustVerifyProperty",
        4,
        NativeFunction::Test262VerifyProperty,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustBuildString",
        1,
        NativeFunction::Test262BuildString,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustToNumbers",
        1,
        NativeFunction::Test262ToNumbers,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustCompareArray",
        2,
        NativeFunction::Test262CompareArray,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustAssertIteratorResult",
        3,
        NativeFunction::Test262AssertIteratorResult,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustAssertPackedArray",
        1,
        NativeFunction::Test262AssertPackedArray,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustAssertNullProtoMutableObject",
        1,
        NativeFunction::Test262AssertNullProtoMutableObject,
    );
    define_global_function(
        env,
        global_this,
        "__quickjsRustAssertNativeFunction",
        1,
        NativeFunction::Test262AssertNativeFn,
    );
    #[cfg(feature = "agents")]
    install_agent_globals(env, global_this);
}

/// Installs the native `$262.agent` primitive globals in every realm (main
/// agent and each worker). The host shim and worker prelude reference these by
/// name to build the `$262.agent` object.
#[cfg(feature = "agents")]
fn install_agent_globals(env: &mut crate::context::Context<'_>, global_this: &Value) {
    for (key, length, native) in [
        ("__quickjsRustAgentStart", 1, NativeFunction::AgentStart),
        (
            "__quickjsRustAgentBroadcast",
            1,
            NativeFunction::AgentBroadcast,
        ),
        (
            "__quickjsRustAgentGetReport",
            0,
            NativeFunction::AgentGetReport,
        ),
        ("__quickjsRustAgentReport", 1, NativeFunction::AgentReport),
        ("__quickjsRustAgentSleep", 1, NativeFunction::AgentSleep),
        (
            "__quickjsRustAgentMonotonicNow",
            0,
            NativeFunction::AgentMonotonicNow,
        ),
        (
            "__quickjsRustAgentReceiveBroadcast",
            1,
            NativeFunction::AgentReceiveBroadcast,
        ),
        ("__quickjsRustAgentLeaving", 0, NativeFunction::AgentLeaving),
    ] {
        define_global_function(env, global_this, key, length, native);
    }
}

fn define_global_function(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    let value = Value::function(Function::new_native(
        Some(key),
        length,
        native,
        false,
        env.realm(),
    ));
    env.insert_realm(key.to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable(key.to_owned(), value);
    }
}

fn define_is_html_dda(env: &mut crate::context::Context<'_>, global_this: &Value) {
    let key = "__quickjsRustIsHTMLDDA";
    let value = Value::function(crate::html_dda::new_is_html_dda_function(
        env.realm(),
        env.realm().atoms(),
    ));
    env.insert_realm(key.to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable(key.to_owned(), value);
    }
}

/// Host `print`: stringifies each argument, joins them with spaces, writes the
/// line to stdout, and returns `undefined`. This is a host shim (QuickJS-NG's
/// `qjs` exposes the same global) used, among other things, by the Test262
/// async `$DONE` channel; the runtime stays unaware of Test262 conventions.
pub(super) fn native_global_print(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut line = String::new();
    for (index, value) in argument_values.iter().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        line.push_str(&to_js_string_with_env(value.clone(), env)?.to_utf8_lossy());
    }
    println!("{line}");
    Ok(Value::undefined())
}

pub(crate) fn native_test262_assert_same_value(
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let actual = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let expected = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if actual.same_value(&expected) {
        return Ok(Value::undefined());
    }
    let message = match argument_values.get(2).as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(message)) if !message.is_empty() => {
            format!("{message} Expected SameValue to be true")
        }
        _ => "Expected SameValue to be true".to_owned(),
    };
    Err(RuntimeError {
        thrown: None,
        message,
    })
}

pub(crate) fn native_test262_verify_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if argument_values.len() < 3 {
        return verify_property_failure(
            "verifyProperty should receive at least 3 arguments: obj, name, and descriptor",
        );
    }
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let key = match argument_values.get(1).as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(key)) => key.clone(),
        _ => return Ok(Value::boolean(false)),
    };
    if !matches!(
        target.view(),
        crate::ValueView::Object(_) | crate::ValueView::Array(_) | crate::ValueView::Function(_)
    ) {
        return Ok(Value::boolean(false));
    }
    if matches!((target).view(), crate::ValueView::Object(object) if crate::typed_array::is_typed_array_object(object))
    {
        return Ok(Value::boolean(false));
    }
    if let Some(options) = argument_values.get(3)
        && !matches!(
            options.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        return Ok(Value::boolean(false));
    }

    let original = crate::object::own_property_descriptor_key(
        target.clone(),
        &PropertyKey::String(key.clone()),
        env,
    )?;
    let desc = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(desc.view(), crate::ValueView::Undefined) {
        if original.is_none() {
            return Ok(Value::boolean(true));
        }
        return verify_property_failure(&format!("{key} descriptor should be undefined"));
    }
    let Some(original) = original else {
        return verify_property_failure(&format!("{key} should be an own property"));
    };
    if original.is_accessor() {
        return Ok(Value::boolean(false));
    }
    let crate::ValueView::Object(desc_object) = desc.view() else {
        if matches!(
            desc.view(),
            crate::ValueView::Array(_) | crate::ValueView::Function(_) | crate::ValueView::Proxy(_)
        ) {
            return Ok(Value::boolean(false));
        }
        return verify_property_failure("The desc argument should be an object or undefined");
    };
    if crate::typed_array::is_typed_array_object(desc_object) {
        return Ok(Value::boolean(false));
    }
    for name in desc_object.own_property_names() {
        let Some(desc_field) = desc_object.own_property_js(&name) else {
            return Ok(Value::boolean(false));
        };
        if desc_field.is_accessor() {
            return Ok(Value::boolean(false));
        }
        match name.as_ascii() {
            Some("value" | "writable" | "enumerable" | "configurable") => {}
            Some("get" | "set") => return Ok(Value::boolean(false)),
            _ => return verify_property_failure(&format!("Invalid descriptor field: {name}")),
        }
    }

    if let Some(expected) = desc_object
        .own_property("value")
        .map(|property| property.value)
    {
        if !expected.same_value(&original.value) {
            return verify_property_failure(&format!("{key} descriptor value mismatch"));
        }
        let actual = property_value_key(target.clone(), &PropertyKey::String(key.clone()), env)?;
        if !expected.same_value(&actual) {
            return verify_property_failure(&format!("{key} value mismatch"));
        }
    }
    if let Some(expected) = optional_bool_descriptor_field(desc_object, "enumerable")? {
        if expected != original.enumerable || expected != is_string_key_enumerable(&target, &key) {
            return verify_property_failure(&format!("{key} descriptor enumerable mismatch"));
        }
    }
    if let Some(expected) = optional_bool_descriptor_field(desc_object, "writable")? {
        if expected != original.writable || expected != is_string_key_writable(&target, &key, env)?
        {
            return verify_property_failure(&format!("{key} descriptor writable mismatch"));
        }
    }
    if let Some(expected) = optional_bool_descriptor_field(desc_object, "configurable")? {
        if expected != original.configurable
            || expected != is_string_key_configurable(&target, &key, &original, env)?
        {
            return verify_property_failure(&format!("{key} descriptor configurable mismatch"));
        }
    }

    Ok(Value::boolean(true))
}

pub(crate) fn native_test262_to_numbers(
    realm: &crate::function::Realm,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    use num_traits::ToPrimitive;

    let Some(crate::ValueView::Object(object)) = argument_values.first().as_ref().map(|v| v.view())
    else {
        return Ok(Value::undefined());
    };
    if !crate::typed_array::is_typed_array_object(object) {
        return Ok(Value::undefined());
    }
    let length = crate::typed_array::typed_array_length(object);
    let values = crate::typed_array::read_view_elements(object, 0, length)
        .into_iter()
        .map(|value| match value.into_owned() {
            crate::ValueOwned::BigInt(big) => Value::number(big.to_f64().unwrap_or(f64::NAN)),
            value => value.into_value(),
        })
        .collect();
    Ok(Value::array(ArrayRef::new(realm, values)))
}

pub(crate) fn native_test262_compare_array(
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (Some(crate::ValueView::Array(actual)), Some(crate::ValueView::Array(expected))) = (
        argument_values.first().as_ref().map(|v| v.view()),
        argument_values.get(1).as_ref().map(|v| v.view()),
    ) else {
        return Ok(Value::boolean(false));
    };
    let Some(actual_values) = actual.dense_argument_values(env) else {
        return Ok(Value::boolean(false));
    };
    let Some(expected_values) = expected.dense_argument_values(env) else {
        return Ok(Value::boolean(false));
    };
    Ok(Value::boolean(
        actual_values.len() == expected_values.len()
            && actual_values
                .iter()
                .zip(expected_values.iter())
                .all(|(actual, expected)| actual.same_value(expected)),
    ))
}

pub(crate) fn native_test262_assert_iterator_result(
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(crate::ValueView::Object(object)) = argument_values.first().as_ref().map(|v| v.view())
    else {
        return Ok(Value::boolean(false));
    };
    let Some(expected_value) = argument_values.get(1) else {
        return Ok(Value::boolean(false));
    };
    let Some(crate::ValueView::Boolean(expected_done)) =
        argument_values.get(2).as_ref().map(|v| v.view())
    else {
        return Ok(Value::boolean(false));
    };
    if !object_uses_default_object_prototype(object, env) || !object.is_extensible() {
        return Ok(Value::boolean(false));
    }
    if !object.own_property_symbols().is_empty()
        || object.own_property_names() != ["value".to_owned(), "done".to_owned()]
    {
        return Ok(Value::boolean(false));
    }
    let Some(value_property) = object.own_property("value") else {
        return Ok(Value::boolean(false));
    };
    let Some(done_property) = object.own_property("done") else {
        return Ok(Value::boolean(false));
    };
    if !is_default_enumerable_data_property(&value_property)
        || !is_default_enumerable_data_property(&done_property)
    {
        return Ok(Value::boolean(false));
    }
    let crate::ValueView::Boolean(actual_done) = done_property.value.view() else {
        return Ok(Value::boolean(false));
    };
    Ok(Value::boolean(
        value_property.value.same_value(expected_value) && actual_done == expected_done,
    ))
}

pub(crate) fn native_test262_assert_packed_array(
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(crate::ValueView::Array(array)) = argument_values.first().as_ref().map(|v| v.view())
    else {
        return Ok(Value::boolean(false));
    };
    if !array.is_extensible()
        || !array.is_length_writable()
        || !env
            .realm()
            .array_prototype()
            .is_some_and(|p| array.uses_prototype_object(&p))
        || !array.property_names().is_empty()
        || !array.own_property_symbols().is_empty()
    {
        return Ok(Value::boolean(false));
    }
    Ok(Value::boolean(
        (0..array.len()).all(|index| array.has_index(index)),
    ))
}

pub(crate) fn native_test262_assert_null_proto_mutable_object(
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let Some(crate::ValueView::Object(object)) = argument_values.first().as_ref().map(|v| v.view())
    else {
        return Ok(Value::boolean(false));
    };
    if object.prototype_slot().is_some()
        || !object.is_extensible()
        || !object.own_property_symbols().is_empty()
    {
        return Ok(Value::boolean(false));
    }
    Ok(Value::boolean(object.own_property_names().into_iter().all(
        |key| {
            object
                .own_property_js(&key)
                .is_some_and(|property| is_default_enumerable_data_property(&property))
        },
    )))
}

fn object_uses_default_object_prototype(
    object: &ObjectRef,
    env: &crate::context::Context<'_>,
) -> bool {
    match (object.prototype_slot(), crate::object_prototype(env)) {
        (Some(crate::Prototype::Object(actual)), Some(expected)) => actual.ptr_eq(&expected),
        _ => false,
    }
}

fn is_default_enumerable_data_property(property: &Property) -> bool {
    !property.is_accessor() && property.writable && property.enumerable && property.configurable
}

fn optional_bool_descriptor_field(
    desc_object: &ObjectRef,
    key: &str,
) -> Result<Option<bool>, RuntimeError> {
    let Some(property) = desc_object.own_property(key) else {
        return Ok(None);
    };
    match property.value.into_owned() {
        crate::ValueOwned::Undefined => Ok(None),
        crate::ValueOwned::Boolean(value) => Ok(Some(value)),
        _ => verify_property_failure(&format!("{key} descriptor field must be boolean")),
    }
}

fn verify_property_failure<T>(message: &str) -> Result<T, RuntimeError> {
    Err(RuntimeError {
        thrown: None,
        message: message.to_owned(),
    })
}

fn is_string_key_enumerable(target: &Value, key: &JsString) -> bool {
    match target.view() {
        crate::ValueView::Object(object) => object
            .property_js(key)
            .is_some_and(|property| property.enumerable),
        crate::ValueView::Array(elements) => crate::array_own_js_property_descriptor(elements, key)
            .is_some_and(|property| property.enumerable),
        crate::ValueView::Function(function) => function_own_js_property_descriptor(function, key)
            .is_some_and(|property| property.enumerable),
        _ => false,
    }
}

fn is_string_key_writable(
    target: &Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let prop_key = PropertyKey::String(key.clone());
    let had_value =
        crate::object::own_property_descriptor_key(target.clone(), &prop_key, env)?.is_some();
    let old_value = property_value_key(target.clone(), &prop_key, env)?;
    let mut new_value =
        if matches!(target.view(), crate::ValueView::Array(_)) && key.eq_str("length") {
            Value::number((u32::MAX) as f64)
        } else {
            Value::string(JsString::from("unlikelyValue"))
        };
    if new_value.same_value(&old_value) {
        new_value = Value::string(JsString::from("unlikelyValue2"));
    }
    let _ = crate::bytecode::set_object_property_key(
        target.clone(),
        prop_key.clone(),
        new_value.clone(),
        env,
    );
    let write_succeeded =
        property_value_key(target.clone(), &prop_key, env)?.same_value(&new_value);
    if write_succeeded {
        if had_value {
            let _ =
                crate::bytecode::set_object_property_key(target.clone(), prop_key, old_value, env)?;
        } else {
            delete_string_key(target, key);
        }
    }
    Ok(write_succeeded)
}

fn is_string_key_configurable(
    target: &Value,
    key: &JsString,
    original: &Property,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let prop_key = PropertyKey::String(key.clone());
    let deleted = delete_string_key(target, key);
    let configurable =
        crate::object::own_property_descriptor_key(target.clone(), &prop_key, env)?.is_none();
    if deleted {
        let _ = define_property_on_value_key(target.clone(), prop_key, original.clone(), env)?;
    }
    Ok(configurable)
}

fn delete_string_key(target: &Value, key: &JsString) -> bool {
    match target.view() {
        crate::ValueView::Object(object) => object.delete_own_property_js(key),
        crate::ValueView::Array(elements) => {
            if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key) {
                elements.delete_index(index)
            } else {
                elements.delete_js_property(key)
            }
        }
        crate::ValueView::Function(function) => function_delete_own_js_property(function, key),
        _ => false,
    }
}

pub(crate) fn native_test262_build_string(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let args = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let lone_code_points = property_value(args.clone(), "loneCodePoints", env)?;
    let ranges = property_value(args, "ranges", env)?;
    let mut result = JsStringBuilder::new();
    append_code_point_list(&mut result, lone_code_points, env)?;
    let ranges_len = array_like_len(ranges.clone(), env)?;
    for index in 0..ranges_len {
        let range = property_value_key(
            ranges.clone(),
            &PropertyKey::String(JsString::from(index.to_string())),
            env,
        )?;
        let start = code_point_from_value(
            property_value_key(
                range.clone(),
                &PropertyKey::String(JsString::from("0")),
                env,
            )?,
            env,
        )?;
        let end = code_point_from_value(
            property_value_key(range, &PropertyKey::String(JsString::from("1")), env)?,
            env,
        )?;
        for code_point in start..=end {
            result.push_code_point(code_point);
        }
    }
    Ok(Value::string(result.finish()))
}

fn append_code_point_list(
    result: &mut JsStringBuilder,
    values: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let length = array_like_len(values.clone(), env)?;
    for index in 0..length {
        let value = property_value_key(
            values.clone(),
            &PropertyKey::String(JsString::from(index.to_string())),
            env,
        )?;
        let code_point = code_point_from_value(value, env)?;
        result.push_code_point(code_point);
    }
    Ok(())
}

fn array_like_len(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Array(array) => Ok(array.len()),
        value => {
            let value = value.into_value();
            to_length_with_env(property_value(value, "length", env)?, env)
        }
    }
}

fn code_point_from_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<u32, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if !number.is_finite() || number < 0.0 || number > 0x10FFFF as f64 || number.trunc() != number {
        return Err(RuntimeError {
            thrown: None,
            message:
                "RangeError: String.fromCodePoint code point must be an integer in [0, 0x10FFFF]"
                    .to_owned(),
        });
    }
    Ok(number as u32)
}

pub(super) fn native_global_is_finite(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(to_number_with_env(value, env)?.is_finite()))
}

pub(super) fn native_global_is_nan(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(to_number_with_env(value, env)?.is_nan()))
}

pub(super) fn native_global_encode_uri(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    encode_uri_string(&source).map(Value::string)
}

pub(super) fn native_global_encode_uri_component(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    encode_uri_component_string(&source).map(Value::string)
}

pub(super) fn native_global_decode_uri(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    decode_uri_string(&source).map(Value::string)
}

pub(super) fn native_global_decode_uri_component(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    decode_uri_component_string(&source).map(Value::string)
}

pub(crate) fn decode_uri_string(source: &JsString) -> Result<JsString, RuntimeError> {
    decode_uri(source, UriDecodeKind::Uri)
}

pub(crate) fn decode_uri_component_string(source: &JsString) -> Result<JsString, RuntimeError> {
    decode_uri(source, UriDecodeKind::Component)
}

pub(crate) fn encode_uri_string(source: &JsString) -> Result<JsString, RuntimeError> {
    encode_uri(source, UriEncodeKind::Uri)
}

pub(crate) fn encode_uri_component_string(source: &JsString) -> Result<JsString, RuntimeError> {
    encode_uri(source, UriEncodeKind::Component)
}

pub(super) fn native_global_eval(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(first) = argument_values.first() else {
        return Ok(Value::undefined());
    };
    let crate::ValueView::String(source) = first.view() else {
        return Ok(first.clone());
    };
    let direct_eval = env.direct_eval_site().is_some();
    let direct_parse_context = direct_eval.then(|| direct_eval_parse_context(env));
    let cached_bytecode = if !source.is_empty()
        && source.len_units() <= crate::context::MAX_DIRECT_EVAL_SOURCE_UNITS
    {
        direct_parse_context
            .as_ref()
            .and_then(|context| env.cached_direct_eval_bytecode(source, context))
    } else {
        None
    };
    let bytecode = match cached_bytecode {
        Some(bytecode) => bytecode,
        None => {
            if let Some(value) = try_eval_regexp_literal_source(source, env)? {
                return Ok(value);
            }
            if eval_source_is_only_comments_and_whitespace(source) {
                return Ok(Value::undefined());
            }
            let caller_strict =
                direct_eval && env.direct_eval_site().is_some_and(|site| site.strict);
            let wtf16_source = source.to_lexer_wtf16();
            let stack_window = env.runtime.stack_policy().active_stack_window();
            let mode = match &direct_parse_context {
                Some(context) => ParseMode::DirectEvalWtf16(context.clone()),
                None => ParseMode::EvalScript,
            };
            let script = parse_with_options(&wtf16_source, ParseOptions { mode, stack_window })
                .map_err(|error| {
                    if error.is_stack_overflow() {
                        env.runtime
                            .stack_policy()
                            .stack_overflow_error(env.creation_context_ref())
                    } else {
                        RuntimeError {
                            thrown: None,
                            message: format!("SyntaxError: {}", error.message),
                        }
                    }
                })?;
            let bytecode = Rc::new(
                crate::bytecode::compile_direct_eval_script_with_stack_window(
                    &script,
                    caller_strict,
                    stack_window,
                )?,
            );
            let cacheable_direct_eval =
                direct_parse_context.is_some() && direct_eval_bytecode_is_cacheable(&bytecode);
            if let Some(context) = &direct_parse_context
                && cacheable_direct_eval
            {
                env.cache_direct_eval_bytecode(source.clone(), context.clone(), bytecode.clone());
            }
            bytecode
        }
    };
    if direct_eval {
        scoped_eval::evaluate(&bytecode, env, bytecode.is_strict())
    } else {
        let mut activation = enter_indirect_eval(env);
        let mut selected = crate::context::Context {
            runtime: env.runtime,
            activation: (&mut activation).into(),
            native: None,
        };
        scoped_eval::evaluate(&bytecode, &mut selected, bytecode.is_strict())
    }
}

pub(crate) fn eval_source_is_only_comments_and_whitespace(source: &JsString) -> bool {
    let units = source.units();
    let len = units.len();
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        if StringUnits::is_ecmascript_whitespace(unit) {
            index += 1;
            continue;
        }
        if unit == u16::from(b'/') {
            match units.unit_at(index + 1) {
                Some(0x002F) => {
                    return !(index + 2..len)
                        .any(|pos| units.unit_at(pos).is_some_and(is_js_line_terminator_unit));
                }
                Some(0x002A) => {
                    index += 2;
                    let mut closed = false;
                    while index + 1 < len {
                        if units.unit_at(index) == Some(u16::from(b'*'))
                            && units.unit_at(index + 1) == Some(u16::from(b'/'))
                        {
                            index += 2;
                            closed = true;
                            break;
                        }
                        index += 1;
                    }
                    if !closed {
                        return false;
                    }
                    continue;
                }
                _ => return false,
            }
        }
        return false;
    }
    true
}

fn is_js_line_terminator_unit(unit: u16) -> bool {
    matches!(unit, 0x000A | 0x000D | 0x2028 | 0x2029)
}

fn enter_indirect_eval(env: &crate::context::Context<'_>) -> crate::context::ActivationContext {
    let mut creation = crate::context::CreationContext::root(env.realm_rc());
    Rc::make_mut(&mut creation).referrer = env.caller().creation.referrer.clone();
    let mut eval_env =
        crate::context::ActivationContext::new(creation, crate::context::ExecutionMode::Eval);
    eval_env.select_global_bindings(true);
    if let Some(global) = env.realm().global_this() {
        eval_env.set_call_owner(crate::context::CallOwner::root(
            global,
            crate::context::OwnerKind::Script,
        ));
    }
    eval_env
}

/// Host `$262.evalScript`: evaluates `source` as a global script in the current
/// realm. Unlike indirect `eval`, a script's top-level lexical declarations
/// (`let`/`const`/`class`) become persistent global lexical bindings, so a
/// later declaration of the same name observes them (and var/function
/// declarations reach the global var environment). Used by the Test262 harness.
pub(super) fn native_eval_script(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let crate::ValueView::String(source) = value.view() else {
        return Ok(value);
    };
    let wtf16_source = source.to_lexer_wtf16();
    let stack_window = env.runtime.stack_policy().active_stack_window();
    let script = parse_with_options(
        &wtf16_source,
        ParseOptions {
            mode: ParseMode::EvalScript,
            stack_window,
        },
    )
    .map_err(|error| {
        if error.is_stack_overflow() {
            env.runtime
                .stack_policy()
                .stack_overflow_error(env.creation_context_ref())
        } else {
            RuntimeError {
                thrown: None,
                message: format!("SyntaxError: {}", error.message),
            }
        }
    })?;
    let mut bytecode = crate::bytecode::compile_direct_eval_script_with_stack_window(
        &script,
        false,
        stack_window,
    )?;
    bytecode.mark_script_lexical_routes();
    let mut eval_env = enter_indirect_eval(env);
    eval_env.select_script_bindings();
    validate_eval_global_lexical_bindings(&bytecode, env, true, true)?;
    let hoisted_function_names = bytecode
        .hoisted_function_names()
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    if !bytecode.is_strict() {
        validate_sloppy_global_eval_declarations(
            &bytecode,
            env,
            &HashSet::new(),
            &hoisted_function_names,
            true,
        )?;
    }
    initialize_eval_script_bindings(
        &bytecode,
        &mut crate::context::Context {
            runtime: env.runtime,
            activation: (&mut eval_env).into(),
            native: None,
        },
    );
    eval_bytecode_with_env(&bytecode, eval_env, env.runtime).value
}

pub(crate) fn try_eval_regexp_literal_source(
    source: &JsString,
    env: &crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let trimmed = source.units().trim_ecmascript();
    let len = trimmed.len();
    if trimmed.unit_at(0) != Some(u16::from(b'/'))
        || matches!(trimmed.unit_at(1), Some(0x002F | 0x002A) | None)
    {
        return Ok(None);
    }

    let mut in_class = false;
    let mut escaped = false;
    let mut close = None;
    for index in 1..len {
        let unit = trimmed.unit_at(index).expect("index < len");
        if escaped {
            if is_js_line_terminator_unit(unit) {
                return Ok(None);
            }
            escaped = false;
            continue;
        }
        match unit {
            0x005C => escaped = true,
            0x005B if !in_class => in_class = true,
            0x005D if in_class => in_class = false,
            0x002F if !in_class => {
                close = Some(index);
                break;
            }
            unit if is_js_line_terminator_unit(unit) => return Ok(None),
            _ => {}
        }
    }
    let Some(close) = close else {
        return Ok(None);
    };

    let mut flags_end = len;
    let mut semicolon = None;
    for absolute in (close + 1)..len {
        let unit = trimmed.unit_at(absolute).expect("absolute < len");
        if unit == u16::from(b';') {
            flags_end = absolute;
            semicolon = Some(absolute);
            break;
        }
        if StringUnits::is_ecmascript_whitespace(unit) {
            flags_end = absolute;
            break;
        }
        if !(unit < 0x80 && (unit as u8).is_ascii_alphabetic()) {
            return Ok(None);
        }
    }

    let rest_start = semicolon.map_or(flags_end, |index| index + 1);
    if !trimmed
        .subslice(rest_start, len)
        .trim_ecmascript()
        .is_empty()
    {
        return Ok(None);
    }

    let pattern = trimmed.slice_to_js_string(1, close);
    let flags = trimmed.slice_to_js_string(close + 1, flags_end);
    crate::regexp::regexp_literal_value(&pattern, &flags, env).map(Some)
}

pub(crate) fn direct_eval_parse_context(env: &crate::context::Context<'_>) -> EvalParseContext {
    EvalParseContext {
        strict: env.direct_eval_site().is_some_and(|site| site.strict),
        in_function: env
            .owner_kind()
            .is_some_and(crate::context::OwnerKind::in_function),
        in_method: env.home_object().is_some(),
        in_derived_constructor: env.super_constructor().is_some(),
        in_field_initializer: env
            .owner_kind()
            .is_some_and(crate::context::OwnerKind::forbids_arguments),
        private_names: env
            .private_environment()
            .map_or_else(Vec::new, |environment| environment.visible_names()),
    }
}

fn validate_eval_global_lexical_bindings(
    bytecode: &crate::bytecode::Bytecode,
    env: &crate::context::Context<'_>,
    include_captured_global_lexicals: bool,
    check_lexical_conflict: bool,
) -> Result<(), RuntimeError> {
    let global_this = env
        .get(GLOBAL_THIS_BINDING)
        .and_then(|value| match value.into_owned() {
            crate::ValueOwned::Object(object) => Some(object),
            _ => None,
        });
    if let Some(global_this) = &global_this {
        for name in bytecode.global_lexical_names() {
            if is_internal_binding_name(name) {
                continue;
            }
            if check_lexical_conflict
                && has_global_lexical_binding(
                    env,
                    global_this,
                    name,
                    include_captured_global_lexicals,
                )
            {
                return Err(RuntimeError {
                    thrown: None,
                    message: format!(
                        "SyntaxError: global lexical declaration `{name}` conflicts with an existing lexical binding"
                    ),
                });
            }
            if global_this
                .own_property(name)
                .is_some_and(|property| !property.configurable)
            {
                return Err(RuntimeError {
                    thrown: None,
                    message: format!(
                        "SyntaxError: global lexical declaration `{name}` conflicts with an existing var binding"
                    ),
                });
            }
        }
    }
    Ok(())
}

fn validate_sloppy_global_eval_declarations(
    bytecode: &crate::bytecode::Bytecode,
    env: &crate::context::Context<'_>,
    caller_locals: &HashSet<String>,
    function_names: &HashSet<String>,
    include_captured_global_lexicals: bool,
) -> Result<(), RuntimeError> {
    let Some(global_this) =
        env.get(GLOBAL_THIS_BINDING)
            .and_then(|value| match value.into_owned() {
                crate::ValueOwned::Object(object) => Some(object),
                _ => None,
            })
    else {
        return Ok(());
    };
    for name in bytecode.hoisted_local_names() {
        if is_internal_binding_name(name) {
            continue;
        }
        if (caller_locals.contains(name) && !global_this.has_own_property(name))
            || has_global_lexical_binding(env, &global_this, name, include_captured_global_lexicals)
        {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "SyntaxError: global var declaration `{name}` conflicts with a global lexical binding"
                ),
            });
        }
    }
    for name in function_names {
        if is_internal_binding_name(name) {
            continue;
        }
        if !can_declare_global_function(&global_this, name) {
            return Err(RuntimeError {
                thrown: None,
                message: format!("TypeError: cannot declare global function `{name}`"),
            });
        }
    }
    for name in bytecode.hoisted_local_names() {
        if is_internal_binding_name(name) {
            continue;
        }
        if function_names.contains(name) {
            continue;
        }
        if !can_declare_global_var(&global_this, name) {
            return Err(RuntimeError {
                thrown: None,
                message: format!("TypeError: cannot declare global var `{name}`"),
            });
        }
    }
    Ok(())
}

fn is_internal_binding_name(name: &str) -> bool {
    name.starts_with('\0')
}

fn has_global_lexical_binding(
    env: &crate::context::Context<'_>,
    global_this: &ObjectRef,
    name: &str,
    _include_captured_global_lexicals: bool,
) -> bool {
    // Declarative and object records may contain the same name. An own
    // global property cannot hide a canonical lexical declaration conflict.
    env.is_global_lexical_binding(name)
        || !global_this.has_own_property(name) && env.realm_contains(name)
}

fn can_declare_global_var(global_this: &ObjectRef, name: &str) -> bool {
    global_this.has_own_property(name) || global_this.is_extensible()
}

fn can_declare_global_function(global_this: &ObjectRef, name: &str) -> bool {
    let Some(existing) = global_this.own_property(name) else {
        return global_this.is_extensible();
    };
    existing.configurable || (!existing.is_accessor() && existing.writable && existing.enumerable)
}

fn initialize_eval_script_bindings(
    bytecode: &crate::bytecode::Bytecode,
    env: &mut crate::context::Context<'_>,
) {
    if env.owner_kind().is_none()
        && let Some(value) = env.selected_global_this().or_else(|| env.get("this"))
    {
        env.set_call_owner(crate::context::CallOwner::root(
            value,
            crate::context::OwnerKind::Script,
        ));
    }
    for name in bytecode.hoisted_local_names() {
        let global_this = env.get(GLOBAL_THIS_BINDING).and_then(Value::into_object);
        if let Some(property) = global_this
            .as_ref()
            .and_then(|object| object.own_property(name))
        {
            if property.is_accessor() {
                if env.can_cache_realm_globals() {
                    env.remove_realm(name);
                }
            } else {
                if env.can_cache_realm_globals() {
                    env.insert_realm(name.to_owned(), property.value);
                }
            }
        } else {
            create_eval_script_global_var_binding(env, name, Value::undefined());
        }
    }
}

fn create_eval_script_global_var_binding(
    env: &mut crate::context::Context<'_>,
    name: &str,
    value: Value,
) {
    let global_this = env
        .get(GLOBAL_THIS_BINDING)
        .and_then(|value| match value.into_owned() {
            crate::ValueOwned::Object(object) => Some(object),
            _ => None,
        });
    if let Some(global_this) = global_this {
        if global_this.has_own_property(name) {
            global_this.set(name.to_owned(), value.clone());
            let value = global_this
                .own_property(name)
                .map(|property| property.value)
                .unwrap_or(value);
            env.insert_realm(name.to_owned(), value);
            return;
        }
        global_this.define_property(
            name.to_owned(),
            Property::data(value.clone(), true, true, false),
        );
    }
    env.insert_realm(name.to_owned(), value);
}

pub(super) fn native_global_escape(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    let mut escaped = JsStringBuilder::with_capacity(source.len_units());
    for code_unit in source.units().iter() {
        if is_escape_unescaped(code_unit) {
            escaped.push_ascii_byte(code_unit as u8);
        } else if code_unit <= 0xFF {
            let _ = write!(escaped, "%{code_unit:02X}");
        } else {
            let _ = write!(escaped, "%u{code_unit:04X}");
        }
    }
    Ok(Value::string(escaped.finish()))
}

fn is_escape_unescaped(code_unit: u16) -> bool {
    matches!(code_unit, 0x41..=0x5A | 0x61..=0x7A | 0x30..=0x39)
        || matches!(code_unit, 0x40 | 0x2A | 0x5F | 0x2B | 0x2D | 0x2E | 0x2F)
}

pub(super) fn native_global_unescape(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let source = to_js_string_with_env(value, env)?;
    let units = source.units();
    let len = units.len();
    let mut output = JsStringBuilder::with_capacity(len);
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        if unit == u16::from(b'%')
            && let Some((code_unit, step)) = parse_hex_escape(units, index)
        {
            output.push_unit(code_unit);
            index += step;
            continue;
        }
        output.push_unit(unit);
        index += 1;
    }
    Ok(Value::string(output.finish()))
}

fn parse_hex_escape(units: StringUnits<'_>, index: usize) -> Option<(u16, usize)> {
    if units.unit_at(index + 1) == Some(u16::from(b'u')) {
        return parse_hex_digits(units, index + 2, 4).map(|unit| (unit, 6));
    }
    parse_hex_digits(units, index + 1, 2).map(|unit| (unit, 3))
}

fn parse_hex_digits(units: StringUnits<'_>, start: usize, count: usize) -> Option<u16> {
    if start + count > units.len() {
        return None;
    }
    let mut value = 0u16;
    for offset in 0..count {
        let digit = hex_digit(units.unit_at(start + offset)?)?;
        value = (value << 4) | (digit as u16);
    }
    Some(value)
}

fn hex_digit(code_unit: u16) -> Option<u32> {
    match code_unit {
        0x30..=0x39 => Some(u32::from(code_unit - 0x30)),
        0x61..=0x66 => Some(u32::from(code_unit - 0x61 + 10)),
        0x41..=0x46 => Some(u32::from(code_unit - 0x41 + 10)),
        _ => None,
    }
}
