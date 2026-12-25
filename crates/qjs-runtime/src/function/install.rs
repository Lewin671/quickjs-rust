use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Prototype, Value};

const FUNCTION_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("apply", 2, NativeFunction::FunctionPrototypeApply),
    BuiltinMethod::new("call", 1, NativeFunction::FunctionPrototypeCall),
    BuiltinMethod::new("bind", 1, NativeFunction::FunctionPrototypeBind),
    BuiltinMethod::new("toString", 0, NativeFunction::FunctionPrototypeToString),
];

pub(crate) fn install_function(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let Some(Prototype::Function(function_prototype)) = env.realm().function_prototype() else {
        panic!("bootstrap Function.prototype")
    };
    let _ = object_prototype;
    let function_constructor = Function::new_native_constructor_with_prototype(
        "Function",
        1,
        NativeFunction::Function,
        Property::fixed_non_enumerable(Value::function(function_prototype.clone())),
        env.realm(),
    );
    env.realm()
        .initialize_function_constructor(function_constructor.clone());
    // %ThrowTypeError% is a single shared intrinsic: the same function object
    // backs `Function.prototype.arguments`/`caller` and the strict
    // `arguments.callee` poison accessor, so their getters compare equal.
    // %ThrowTypeError% (ES2024 10.2.4.1) has an empty `name`, and its `length`
    // (0) and `name` are non-configurable; the object itself is frozen and
    // non-extensible.
    let throw_type_error_function = Function::new_native_static(
        Some(""),
        0,
        NativeFunction::ThrowTypeError,
        false,
        env.realm(),
    );
    throw_type_error_function.freeze();
    env.realm()
        .initialize_throw_type_error(throw_type_error_function.clone());
    let throw_type_error = Value::function(throw_type_error_function);
    let restricted_property = Property::accessor(
        Some(throw_type_error.clone()),
        Some(throw_type_error),
        false,
        true,
    );
    // %Function.prototype% has `length` (0) and an empty `name` defined
    // immediately before `constructor` and the prototype methods so the
    // built-in property order matches the spec.
    install_function_methods_with_extras(
        &function_prototype,
        vec![
            (
                "length",
                Property::data(Value::number(0.0), false, false, true),
            ),
            (
                "name",
                Property::data(
                    Value::string(crate::JsString::default()),
                    false,
                    false,
                    true,
                ),
            ),
            (
                "constructor",
                Property::non_enumerable(Value::function(function_constructor.clone())),
            ),
        ],
        FUNCTION_PROTOTYPE_METHODS,
        vec![
            ("arguments", restricted_property.clone()),
            ("caller", restricted_property),
        ],
        env.realm(),
    );

    install_global_binding(
        env,
        global_this,
        "Function",
        Value::function(function_constructor),
    );
}
