use std::rc::Rc;

use qjs_ast::Stmt;
use qjs_parser::{ParseMode, ParseOptions, parse_with_options};

use crate::function::CompiledUserFunction;
use crate::value::JsStringBuilder;
use crate::{
    Function, JsString, NativeFunction, Property, PropertyKey, Prototype, RuntimeError, Value,
    array::array_like_values_with_env, object::boxed_primitive, property_value,
    to_js_string_with_env, to_length_with_env,
};

pub(crate) fn native_function(
    constructor: &Function,
    _this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let created = build_dynamic_function(
        constructor,
        "Function",
        "function",
        false,
        false,
        argument_values,
        env,
    )?;
    // `new Function(...)` derives the [[Prototype]] from new.target, but a plain
    // `Function(...)` call must ignore the ambient new.target (e.g. when invoked
    // inside another constructor's body) and use %Function.prototype%.
    let prototype_slot = dynamic_function_prototype_slot(constructor, is_construct, env)?;
    created
        .set_internal_prototype_slot(prototype_slot)
        .map_err(|_| RuntimeError {
            thrown: None,
            message: "TypeError: dynamic function prototype could not be set".to_owned(),
        })?;
    Ok(Value::function(created))
}

pub(crate) fn native_generator_function(
    constructor: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let created = build_dynamic_function(
        constructor,
        "GeneratorFunction",
        "function*",
        true,
        false,
        argument_values,
        env,
    )?;
    let prototype_slot = dynamic_function_prototype_slot(constructor, is_construct, env)?;
    crate::generator::wire_generator_function_intrinsics(&created, env);
    created
        .set_internal_prototype_slot(prototype_slot)
        .map_err(|_| RuntimeError {
            thrown: None,
            message: "TypeError: dynamic generator function prototype could not be set".to_owned(),
        })?;
    Ok(Value::function(created))
}

pub(crate) fn native_async_function_constructor(
    constructor: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let created = build_dynamic_function(
        constructor,
        "AsyncFunction",
        "async function",
        false,
        true,
        argument_values,
        env,
    )?;
    let prototype_slot = dynamic_function_prototype_slot(constructor, is_construct, env)?;
    crate::async_function::wire_async_function_intrinsics(&created, env);
    created
        .set_internal_prototype_slot(prototype_slot)
        .map_err(|_| RuntimeError {
            thrown: None,
            message: "TypeError: dynamic async function prototype could not be set".to_owned(),
        })?;
    Ok(Value::function(created))
}

pub(crate) fn native_async_generator_function_constructor(
    constructor: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let created = build_dynamic_function(
        constructor,
        "AsyncGeneratorFunction",
        "async function*",
        true,
        true,
        argument_values,
        env,
    )?;
    let prototype_slot = dynamic_function_prototype_slot(constructor, is_construct, env)?;
    crate::async_generator::wire_async_generator_function_intrinsics(&created, env);
    created
        .set_internal_prototype_slot(prototype_slot)
        .map_err(|_| RuntimeError {
            thrown: None,
            message: "TypeError: dynamic async generator function prototype could not be set"
                .to_owned(),
        })?;
    Ok(Value::function(created))
}

fn dynamic_function_prototype_slot(
    constructor: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Prototype>, RuntimeError> {
    if is_construct {
        crate::native_construct_prototype_slot(constructor, env)
    } else {
        Ok(constructor
            .creation_realm()
            .intrinsic_default_prototype(constructor.native))
    }
}

fn build_dynamic_function(
    constructor: &Function,
    constructor_name: &str,
    function_prefix: &str,
    is_generator: bool,
    is_async: bool,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Function, RuntimeError> {
    let (params, body) = function_source_parts(argument_values, env)?;
    let mut source_builder = JsStringBuilder::with_capacity(
        function_prefix.len() + params.len_units() + body.len_units() + 18,
    );
    source_builder.push_str(function_prefix);
    source_builder.push_str(" anonymous(");
    source_builder.push_js_string(&params);
    source_builder.push_str("\n) {\n");
    source_builder.push_js_string(&body);
    source_builder.push_str("\n}");
    let source = source_builder.finish();
    let wtf16_source = source.to_lexer_wtf16();
    let stack_window = env.runtime.stack_policy().active_stack_window();
    let script = parse_with_options(
        &wtf16_source,
        ParseOptions {
            mode: ParseMode::DynamicFunctionWtf16,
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
                message: format!(
                    "SyntaxError: invalid {constructor_name} constructor source: {}",
                    error.message
                ),
            }
        }
    })?;

    let body_source = script.source.clone();
    let source_is_wtf16 = script.source_is_wtf16;
    let mut first_stmt = script.body.into_iter().next();
    let Some(Stmt::FunctionDecl {
        name,
        params,
        body,
        is_generator: parsed_generator,
        is_async: parsed_async,
        ..
    }) = first_stmt.as_mut()
    else {
        return Err(RuntimeError {
            thrown: None,
            message: format!(
                "{constructor_name} constructor did not produce a function declaration"
            ),
        });
    };
    let name = std::mem::take(name);
    let params = std::mem::replace(params, qjs_ast::FunctionParams::new(Vec::new(), None));
    let body = std::mem::take(body);
    let parsed_generator = *parsed_generator;
    let parsed_async = *parsed_async;
    if parsed_generator != is_generator || parsed_async != is_async {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{constructor_name} constructor produced the wrong function kind"),
        });
    }

    let is_strict = crate::function::is_strict_function_body(&body);
    let local_names = crate::function::collect_function_local_names(None, &params, &body, true);
    let bytecode = crate::bytecode::compile_function_body_with_source_and_stack_window(
        &params,
        &body,
        is_strict,
        is_generator,
        is_async,
        &body_source,
        source_is_wtf16,
        stack_window,
    )?;
    let creation = dynamic_function_creation(constructor, env);
    let created = Function::new_user_compiled(CompiledUserFunction {
        name: Some(JsString::from(name)),
        has_name_binding: false,
        params: Rc::new(params),
        creation,
        bytecode: Rc::new(bytecode),
        source_text: Some(source),
        local_names: local_names.into(),
        constructable: !is_generator && !is_async,
        is_strict,
        lexical_this: false,
        lexical_arguments: false,
        lexical_call: None,
        is_generator,
        is_async,
        is_class_constructor: false,
        is_derived_constructor: false,
        owner_kind: crate::context::OwnerKind::Function,
        home_object: None,
        super_constructor: None,
        lexical_scope: None,
        upvalues: Vec::new(),
    });
    Ok(created)
}

fn dynamic_function_creation(
    constructor: &Function,
    env: &crate::context::Context<'_>,
) -> Rc<crate::context::CreationContext> {
    let mut creation = crate::context::CreationContext::root(constructor.creation_realm().clone());
    if env.module_host_ref().is_some() {
        let selected = Rc::make_mut(&mut creation);
        selected.referrer = env.caller().creation.referrer.clone();
        selected.module = None;
        selected.private = None;
    }
    creation
}

pub(crate) fn is_callable_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn function_source_parts(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<(JsString, JsString), RuntimeError> {
    let Some((body, params)) = argument_values.split_last() else {
        return Ok((JsString::default(), JsString::default()));
    };

    let mut params_builder = JsStringBuilder::new();
    for (index, value) in params.iter().cloned().enumerate() {
        if index > 0 {
            params_builder.push_ascii_byte(b',');
        }
        let part = to_js_string_with_env(value, env)?;
        params_builder.push_js_string(&part);
    }
    let body = to_js_string_with_env(body.clone(), env)?;
    Ok((params_builder.finish(), body))
}

pub(crate) fn native_function_prototype_apply(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_callable_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Function.prototype.apply target is not callable".to_owned(),
        });
    }

    let call_this = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let Some(result) = apply_dense_native_fast_path(&this_value, argument_values, env) {
        return result;
    }
    let apply_arguments = apply_argument_list(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    crate::call_function(this_value, call_this, apply_arguments, env, false)
}

/// The `fn.apply(this, denseArray)` fast path for self-contained native
/// targets (currently `String.fromCodePoint`): reads the argument array
/// straight out of dense element storage and computes the result without
/// building a forwarding call environment.
pub(crate) fn apply_dense_native_fast_path(
    target: &Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let function = target.as_function()?;
    if function.native_kind() != Some(NativeFunction::StringFromCodePoint) {
        return None;
    }
    let array = argument_values.get(1).and_then(crate::Value::as_array)?;
    array.with_dense_argument_elements(env, |elements| {
        crate::string::string_from_code_point_numbers(elements)
            .map(|result| result.map(Value::string))
    })?
}

pub(crate) fn apply_argument_list(
    arg_array: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    match arg_array.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Ok(Vec::new()),
        crate::ValueOwned::Array(array) => {
            if let Some(values) = array.dense_argument_values(env) {
                return Ok(values);
            }
            let receiver = Value::array(array.clone());
            (0..array.len())
                .map(|index| property_value(receiver.clone(), &index.to_string(), env))
                .collect()
        }
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            Err(apply_argument_list_type_error())
        }
        arg_array @ (crate::ValueOwned::Object(_) | crate::ValueOwned::Proxy(_)) => {
            array_like_values_with_env(
                arg_array.into_value(),
                "Function.prototype.apply argument list",
                env,
            )
        }
        arg_array @ crate::ValueOwned::Function(_) => {
            let arg_array = arg_array.into_value();
            let length =
                to_length_with_env(property_value(arg_array.clone(), "length", env)?, env)?;
            (0..length)
                .map(|index| property_value(arg_array.clone(), &index.to_string(), env))
                .collect()
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_) => Err(apply_argument_list_type_error()),
    }
}

fn apply_argument_list_type_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Function.prototype.apply argument list must be an object".to_owned(),
    }
}

pub(crate) fn native_function_prototype_call(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_callable_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Function.prototype.call target is not callable".to_owned(),
        });
    }

    let call_this = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    super::call_function_slice(
        &this_value,
        call_this,
        argument_values.get(1..).unwrap_or_default(),
        env,
    )
}

pub(crate) fn native_function_prototype_bind(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_callable_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Function.prototype.bind target is not callable".to_owned(),
        });
    }

    let bound_this = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let bound_arguments = argument_values.iter().skip(1).cloned().collect::<Vec<_>>();
    let arg_count = bound_arguments.len() as f64;

    let proto_value =
        crate::object::native_object_get_prototype_of(std::slice::from_ref(&this_value), env)?;
    let proto_slot = match proto_value.into_owned() {
        crate::ValueOwned::Null => None,
        other => {
            let other = other.into_value();
            crate::property::prototype_value_to_slot(other, env)
        }
    };

    let length_key = PropertyKey::String(JsString::from("length"));
    let has_own_length = match (this_value).view() {
        crate::ValueView::Function(function) => function.own_property("length").is_some(),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            &length_key,
            env,
            |target, env| crate::object::own_property_descriptor_key(target, &length_key, env),
        )?
        .is_some(),
        _ => false,
    };
    let target_length = if has_own_length {
        property_value(this_value.clone(), "length", env)?
    } else {
        Value::number(0.0)
    };
    let bound_length = match target_length.into_owned() {
        crate::ValueOwned::Number(value) if value == f64::INFINITY => f64::INFINITY,
        crate::ValueOwned::Number(value) if value == f64::NEG_INFINITY => 0.0,
        crate::ValueOwned::Number(value) => {
            let as_int = if value.is_nan() { 0.0 } else { value.trunc() };
            (as_int - arg_count).max(0.0)
        }
        _ => 0.0,
    };

    let target_name = property_value(this_value.clone(), "name", env)?;
    let bound_name = match target_name.into_owned() {
        crate::ValueOwned::String(name) => {
            let mut builder = JsStringBuilder::with_capacity(6 + name.len_units());
            builder.push_str("bound ");
            builder.push_js_string(&name);
            builder.finish()
        }
        _ => JsString::from("bound "),
    };

    let bound = Function::new_bound(this_value, bound_this, bound_arguments, 0, env.realm());
    let _ = bound.set_internal_prototype_slot(proto_slot);
    bound.define_property(
        "length".to_owned(),
        Property::data(Value::number(bound_length), false, false, true),
    );
    bound.define_property(
        "name".to_owned(),
        Property::data(Value::string(bound_name), false, false, true),
    );
    Ok(Value::function(bound))
}

pub(crate) fn native_function_prototype_has_instance(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_callable_value(&this_value) {
        return Ok(Value::boolean(false));
    }
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    crate::operations::ordinary_has_instance(value, this_value, env).map(Value::boolean)
}

pub(crate) fn native_function_prototype_to_string(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let source_function = match (this_value).view() {
        crate::ValueView::Function(function) => Some(function.clone()),
        _ => None,
    };
    if let Some(function) = source_function
        && let Some(source) = function.source_text()
    {
        return Ok(Value::string(source.clone()));
    }
    let name = match (this_value).view() {
        crate::ValueView::Function(function) => function.name.clone().unwrap_or_default(),
        crate::ValueView::Proxy(proxy) if crate::proxy::proxy_is_callable(proxy) => {
            callable_proxy_target_name(proxy)
        }
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Function.prototype.toString requires a callable receiver"
                    .to_owned(),
            });
        }
    };
    let mut out = JsStringBuilder::with_capacity(name.len_units() + 29);
    out.push_str("function ");
    out.push_js_string(&name);
    out.push_str("() { [native code] }");
    Ok(Value::string(out.finish()))
}

fn callable_proxy_target_name(proxy: &crate::proxy::ProxyRef) -> JsString {
    let mut target = proxy.target();
    loop {
        match target.into_owned() {
            crate::ValueOwned::Function(function) => {
                return function.name.clone().unwrap_or_default();
            }
            crate::ValueOwned::Proxy(inner) => target = inner.target(),
            _ => return JsString::default(),
        }
    }
}

pub(crate) fn native_throw_type_error() -> Result<Value, RuntimeError> {
    Err(RuntimeError {
        thrown: None,
        message: "TypeError: restricted function property access".to_owned(),
    })
}

pub(crate) fn function_call_this(
    this_arg: Option<Value>,
    env: &crate::context::Context<'_>,
    is_strict: bool,
) -> Value {
    let this_value = this_arg.unwrap_or(Value::undefined());
    match this_value.view() {
        crate::ValueView::Null | crate::ValueView::Undefined if !is_strict => {
            env.global_this().unwrap_or(Value::undefined())
        }
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::BigInt(_)
            if !is_strict =>
        {
            boxed_primitive(this_value, env).expect("primitive value should box")
        }
        crate::ValueView::Object(object)
            if !is_strict && crate::symbol::is_symbol_primitive(object) =>
        {
            boxed_primitive(this_value, env).expect("primitive value should box")
        }
        _ => this_value,
    }
}
