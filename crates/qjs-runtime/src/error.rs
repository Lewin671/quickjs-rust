use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, function_prototype,
    has_property, property_value, property_value_key, symbol, to_js_string_with_env,
};

const NATIVE_ERRORS: &[(&str, NativeFunction)] = &[
    ("EvalError", NativeFunction::EvalError),
    ("RangeError", NativeFunction::RangeError),
    ("ReferenceError", NativeFunction::ReferenceError),
    ("SyntaxError", NativeFunction::SyntaxError),
    ("TypeError", NativeFunction::TypeError),
    ("URIError", NativeFunction::UriError),
];

pub(crate) fn install_error(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let error_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    let error_function =
        Function::new_native(Some("Error"), 1, NativeFunction::Error, true, env.realm());
    error_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(error_function.clone()),
    );
    error_prototype
        .define_non_enumerable("name".to_owned(), Value::string("Error".to_owned().into()));
    error_prototype.define_non_enumerable(
        "message".to_owned(),
        Value::string(crate::JsString::default()),
    );
    error_prototype.define_non_enumerable(
        "toString".to_owned(),
        Value::function(Function::new_native(
            Some("toString"),
            0,
            NativeFunction::ErrorPrototypeToString,
            false,
            env.realm(),
        )),
    );
    let is_error_function = Function::new_native(
        Some("isError"),
        1,
        NativeFunction::ErrorIsError,
        false,
        env.realm(),
    );
    define_function_name(&is_error_function, "isError");
    error_function.define_property(
        "isError".to_owned(),
        Property::non_enumerable(Value::function(is_error_function)),
    );
    error_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(error_prototype.clone())),
    );
    define_function_name(&error_function, "Error");

    env.realm().initialize_error_intrinsic(
        crate::context::ErrorKind::Error,
        error_function.clone(),
        error_prototype,
    );
    let error_value = Value::function(error_function);
    env.insert_realm("Error".to_owned(), error_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Error".to_owned(), error_value.clone());
    }

    let crate::ValueOwned::Function(error_function) = error_value.into_owned() else {
        unreachable!("Error constructor must be a function");
    };
    let Some(crate::ValueOwned::Object(error_prototype)) = (error_function
        .own_property("prototype")
        .map(|property| property.value.clone()))
    .map(crate::Value::into_owned) else {
        unreachable!("Error constructor must have a prototype");
    };

    for (name, native) in NATIVE_ERRORS {
        install_native_error(
            env,
            global_this,
            &error_function,
            &error_prototype,
            name,
            *native,
        );
    }
    install_native_error(
        env,
        global_this,
        &error_function,
        &error_prototype,
        "AggregateError",
        NativeFunction::AggregateError,
    );
    install_native_error(
        env,
        global_this,
        &error_function,
        &error_prototype,
        "SuppressedError",
        NativeFunction::SuppressedError,
    );
}

pub(crate) fn native_error(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = allocate_error_receiver(function, this_value, is_construct, env)?;
    ensure_default_error_prototype(&object, function);
    define_error_data(&object);
    if let Some(message) = argument_values.first() {
        if !matches!(message.view(), crate::ValueView::Undefined) {
            object.define_property(
                "message".to_owned(),
                Property::data(
                    Value::string(to_js_string_with_env(message.clone(), env)?),
                    false,
                    true,
                    true,
                ),
            );
        }
    }
    install_error_cause(&object, argument_values.get(1).cloned(), env)?;
    Ok(Value::object(object))
}

pub(crate) fn native_aggregate_error(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = allocate_error_receiver(function, this_value, is_construct, env)?;
    ensure_default_error_prototype(&object, function);
    define_error_data(&object);
    if let Some(message) = argument_values.get(1) {
        if !matches!(message.view(), crate::ValueView::Undefined) {
            object.define_property(
                "message".to_owned(),
                Property::data(
                    Value::string(to_js_string_with_env(message.clone(), env)?),
                    false,
                    true,
                    true,
                ),
            );
        }
    }
    install_error_cause(&object, argument_values.get(2).cloned(), env)?;
    let errors = aggregate_error_errors(argument_values.first().cloned(), env)?;
    object.define_property(
        "errors".to_owned(),
        Property::data(errors, false, true, true),
    );
    Ok(Value::object(object))
}

pub(crate) fn native_suppressed_error(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = allocate_error_receiver(function, this_value, is_construct, env)?;
    ensure_default_error_prototype(&object, function);
    define_error_data(&object);
    if let Some(message) = argument_values.get(2) {
        if !matches!(message.view(), crate::ValueView::Undefined) {
            object.define_property(
                "message".to_owned(),
                Property::data(
                    Value::string(to_js_string_with_env(message.clone(), env)?),
                    false,
                    true,
                    true,
                ),
            );
        }
    }
    object.define_property(
        "error".to_owned(),
        Property::data(
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            false,
            true,
            true,
        ),
    );
    object.define_property(
        "suppressed".to_owned(),
        Property::data(
            argument_values
                .get(1)
                .cloned()
                .unwrap_or(Value::undefined()),
            false,
            true,
            true,
        ),
    );
    Ok(Value::object(object))
}

fn allocate_error_receiver(
    function: &Function,
    this_value: Value,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<ObjectRef, RuntimeError> {
    if is_construct {
        match this_value.into_owned() {
            crate::ValueOwned::Object(object) => Ok(object),
            _ => Ok(ObjectRef::with_prototype_slot(
                HashMap::new(),
                crate::native_construct_prototype_slot(function, env)?,
                env.realm().atoms(),
            )),
        }
    } else {
        Ok(ObjectRef::with_prototype_slot(
            HashMap::new(),
            function
                .creation_realm()
                .intrinsic_default_prototype(function.native)
                .or_else(|| function_prototype(function).map(crate::Prototype::Object)),
            env.realm().atoms(),
        ))
    }
}

pub(crate) fn create_suppressed_error(
    error: Value,
    suppressed: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(function) = env
        .realm()
        .error_constructor(crate::context::ErrorKind::SuppressedError)
    else {
        return Ok(Value::string("SuppressedError".to_owned().into()));
    };
    native_suppressed_error(
        &function,
        Value::undefined(),
        &[error, suppressed, Value::string(crate::JsString::default())],
        false,
        env,
    )
}

fn ensure_default_error_prototype(object: &ObjectRef, function: &Function) {
    if object.prototype_slot().is_none() {
        let _ = object.set_prototype(function_prototype(function));
    }
}

fn aggregate_error_errors(
    errors: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(errors) = errors else {
        return Err(aggregate_error_errors_not_iterable());
    };
    match errors.into_owned() {
        crate::ValueOwned::Array(errors) => Ok(Value::array(errors)),
        crate::ValueOwned::Undefined | crate::ValueOwned::Null => {
            Err(aggregate_error_errors_not_iterable())
        }
        value => {
            let value = value.into_value();
            if aggregate_errors_is_iterable(value.clone(), env)? {
                let array_constructor = env
                    .realm()
                    .intrinsic_constructor(crate::context::IntrinsicConstructor::Array)
                    .map(Value::function)
                    .unwrap_or(Value::undefined());
                crate::array::native_array_from(array_constructor, &[value], env)
            } else {
                Err(aggregate_error_errors_not_iterable())
            }
        }
    }
}

fn aggregate_error_errors_not_iterable() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: AggregateError errors must be iterable".to_owned(),
    }
}

fn aggregate_errors_is_iterable(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Ok(false);
    };
    let iterator_method =
        property_value_key(value, &crate::PropertyKey::Symbol(iterator_symbol), env)?;
    Ok(!matches!(
        iterator_method.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ))
}

fn install_error_cause(
    object: &ObjectRef,
    options: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let Some(options) = options else {
        return Ok(());
    };
    if !is_object_value(&options) || !has_property(options.clone(), env, "cause")? {
        return Ok(());
    }
    let cause = property_value(options, "cause", env)?;
    object.define_property("cause".to_owned(), Property::data(cause, false, true, true));
    Ok(())
}

fn is_object_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

pub(crate) fn is_native_error(native: NativeFunction) -> bool {
    native_error_name(native).is_some()
}

pub(crate) fn native_error_prototype_to_string(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_error_to_string_receiver_object(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "Error.prototype.toString called on non-object".to_owned(),
        });
    }

    let name = match (property_value(this_value.clone(), "name", env)?).into_owned() {
        crate::ValueOwned::Undefined => crate::JsString::from("Error"),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
    };
    let message = match (property_value(this_value, "message", env)?).into_owned() {
        crate::ValueOwned::Undefined => crate::JsString::default(),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
    };

    Ok(Value::string(match (name.is_empty(), message.is_empty()) {
        (true, true) => crate::JsString::default(),
        (true, false) => message,
        (false, true) => name,
        (false, false) => {
            let mut builder = crate::value::JsStringBuilder::with_capacity(
                name.len_units() + 2 + message.len_units(),
            );
            builder.push_js_string(&name);
            builder.push_str(": ");
            builder.push_js_string(&message);
            builder.finish()
        }
    }))
}

fn is_error_to_string_receiver_object(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

pub(crate) fn native_error_is_error(argument_values: &[Value]) -> Value {
    Value::boolean(matches!(
        argument_values.first().as_ref().map(|v| v.view()),
        Some(crate::ValueView::Object(object)) if is_error_object(object)
    ))
}

pub(crate) fn is_error_object(object: &ObjectRef) -> bool {
    object.is_error_object()
}

/// Materializes the thrown JavaScript value for a `RuntimeError`.
///
/// Engine-internal errors carry their reason in `thrown` when one exists;
/// otherwise the `message` encodes a native error (`"TypeError: ..."`) that is
/// reconstructed into a real Error object using stable realm prototypes. This
/// mirrors the VM's catch-path reification so values rejected from native code
/// (combinators, async functions) are observably `instanceof TypeError`.
pub(crate) fn runtime_error_to_value(
    error: RuntimeError,
    env: &crate::context::Context<'_>,
) -> Value {
    if let Some(thrown) = error.thrown {
        return *thrown;
    }
    let message = error
        .message
        .trim_start_matches("throw statement executed: ");
    if let Some(detail) = message.strip_prefix("InternalError: ")
        && let Some(value) = intrinsic_error_from_creation(
            env.creation_context_ref(),
            crate::context::ErrorKind::Error,
            detail,
        )
    {
        if let crate::ValueView::Object(object) = value.view() {
            object.define_property(
                "name".into(),
                Property::data(Value::string("InternalError".into()), false, true, true),
            );
        }
        return value;
    }
    let (constructor_name, detail) = split_native_error_message(message);
    if let Some(kind) = crate::context::ErrorKind::from_name(constructor_name)
        && let Some(value) =
            intrinsic_error_from_creation(env.creation_context_ref(), kind, &detail)
    {
        return value;
    }
    Value::string(message.to_owned().into())
}

/// Preserve the intrinsic realm while its originating execution context is live.
/// Explicit thrown values retain their original identity.
#[cold]
#[inline(never)]
pub(crate) fn capture_error_origin(
    mut error: RuntimeError,
    context: &crate::context::Context<'_>,
) -> RuntimeError {
    if error.is_interrupted() || context.runtime.stack_policy.is_interrupted() {
        return RuntimeError::interrupted();
    }
    if error.thrown.is_none() {
        let value = runtime_error_to_value(
            RuntimeError {
                thrown: None,
                message: error.message.clone(),
            },
            context,
        );
        error.thrown = Some(Box::new(value));
    }
    error
}

/// Pure error materialization: message is already a JS string and no options
/// are supplied, so this performs no coercion, property Get or native call.
pub(crate) fn intrinsic_error_from_creation(
    creation: &crate::context::CreationContext,
    kind: crate::context::ErrorKind,
    message: &str,
) -> Option<Value> {
    let prototype = creation.realm.error_prototype(kind)?;
    Some(error_value_with_prototype(prototype, message))
}

pub(crate) fn error_value_with_prototype(prototype: ObjectRef, message: &str) -> Value {
    let domain = prototype.domain();
    let object = ObjectRef::with_prototype(HashMap::new(), Some(prototype), &domain);
    define_error_data(&object);
    object.define_property(
        "message".into(),
        Property::data(Value::string(message.to_owned().into()), false, true, true),
    );
    Value::object(object)
}

/// Splits a `"TypeError: detail"`-style message into its constructor name and
/// detail, defaulting to `TypeError` when no recognised prefix is present.
fn split_native_error_message(message: &str) -> (&'static str, String) {
    for (name, _) in NATIVE_ERRORS {
        if let Some(detail) = message
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix(": "))
        {
            return (name, detail.to_owned());
        }
    }
    if let Some(detail) = message
        .strip_prefix("Error")
        .and_then(|rest| rest.strip_prefix(": "))
    {
        return ("Error", detail.to_owned());
    }
    ("TypeError", message.to_owned())
}

pub(crate) fn error_object_to_string(object: &ObjectRef) -> Option<String> {
    if !is_error_object(object) {
        return None;
    }
    let name = match object.get("name").as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(value)) if !value.is_empty() => value.to_string(),
        Some(crate::ValueView::String(_)) => return object_message(object),
        Some(crate::ValueView::Undefined) | None => "Error".to_owned(),
        _ => "Error".to_owned(),
    };
    let Some(message) = object_message(object) else {
        return Some(name);
    };
    if message.is_empty() {
        Some(name)
    } else {
        Some(format!("{name}: {message}"))
    }
}

fn define_error_data(object: &ObjectRef) {
    object.mark_error_object();
}

fn install_native_error(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    error_function: &Function,
    error_prototype: &ObjectRef,
    name: &str,
    native: NativeFunction,
) {
    let prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(error_prototype.clone()),
        env.realm().atoms(),
    );
    let length = match name {
        "AggregateError" => 2,
        "SuppressedError" => 3,
        _ => 1,
    };
    let function = Function::new_native(Some(name), length, native, true, env.realm());
    // Native error constructors have the creating realm's `%Error%` as their
    // real [[Prototype]]; global rebinding must not replace that fixed identity.
    function
        .set_internal_prototype_slot(Some(crate::Prototype::Function(error_function.clone())))
        .expect("native Error constructor prototype initialized once");
    prototype.define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
    prototype.define_non_enumerable("name".to_owned(), Value::string(name.to_owned().into()));
    prototype.define_non_enumerable(
        "message".to_owned(),
        Value::string(crate::JsString::default()),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
    );
    define_function_name(&function, name);

    let kind = crate::context::ErrorKind::from_name(name).expect("installed native error kind");
    env.realm()
        .initialize_error_intrinsic(kind, function.clone(), prototype);
    let value = Value::function(function);
    env.insert_realm(name.to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable(name.to_owned(), value);
    }
}

fn native_error_name(native: NativeFunction) -> Option<&'static str> {
    match native {
        NativeFunction::EvalError => Some("EvalError"),
        NativeFunction::RangeError => Some("RangeError"),
        NativeFunction::ReferenceError => Some("ReferenceError"),
        NativeFunction::SyntaxError => Some("SyntaxError"),
        NativeFunction::TypeError => Some("TypeError"),
        NativeFunction::UriError => Some("URIError"),
        NativeFunction::AggregateError => Some("AggregateError"),
        NativeFunction::SuppressedError => Some("SuppressedError"),
        _ => None,
    }
}

fn define_function_name(function: &Function, name: &str) {
    function.define_property(
        "name".to_owned(),
        Property::data(Value::string(name.to_owned().into()), false, false, true),
    );
}

fn object_message(object: &ObjectRef) -> Option<String> {
    match object.get("message").as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(value)) => Some(value.to_string()),
        Some(crate::ValueView::Undefined) | None => Some(String::new()),
        _ => None,
    }
}
