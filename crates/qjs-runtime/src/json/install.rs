use std::collections::HashMap;

use crate::builtins::install::{BuiltinMethod, install_global_binding, install_object_methods};
use crate::{NativeFunction, ObjectRef, Value, symbol};

const JSON_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("parse", 2, NativeFunction::JsonParse),
    BuiltinMethod::new("rawJSON", 1, NativeFunction::JsonRawJson),
    BuiltinMethod::new("isRawJSON", 1, NativeFunction::JsonIsRawJson),
    BuiltinMethod::new("stringify", 3, NativeFunction::JsonStringify),
];

#[cold]
#[inline(never)]
pub(crate) fn install_json(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let json_object =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    json_object.set_to_string_tag("JSON");
    symbol::define_well_known_to_string_tag(env, &json_object, "JSON");
    install_object_methods(&json_object, JSON_METHODS, env.realm());
    install_global_binding(env, global_this, "JSON", Value::object(json_object));
}
