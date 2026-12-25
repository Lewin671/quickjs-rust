use std::collections::HashMap;

use crate::builtins::install::{BuiltinMethod, install_global_binding, install_object_methods};
use crate::{NativeFunction, ObjectRef, Value};

const REFLECT_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("apply", 3, NativeFunction::ReflectApply),
    BuiltinMethod::new("construct", 2, NativeFunction::ReflectConstruct),
    BuiltinMethod::new("defineProperty", 3, NativeFunction::ReflectDefineProperty),
    BuiltinMethod::new("deleteProperty", 2, NativeFunction::ReflectDeleteProperty),
    BuiltinMethod::new("get", 2, NativeFunction::ReflectGet),
    BuiltinMethod::new("getPrototypeOf", 1, NativeFunction::ReflectGetPrototypeOf),
    BuiltinMethod::new(
        "getOwnPropertyDescriptor",
        2,
        NativeFunction::ReflectGetOwnPropertyDescriptor,
    ),
    BuiltinMethod::new("has", 2, NativeFunction::ReflectHas),
    BuiltinMethod::new("isExtensible", 1, NativeFunction::ReflectIsExtensible),
    BuiltinMethod::new("ownKeys", 1, NativeFunction::ReflectOwnKeys),
    BuiltinMethod::new(
        "preventExtensions",
        1,
        NativeFunction::ReflectPreventExtensions,
    ),
    BuiltinMethod::new("set", 3, NativeFunction::ReflectSet),
    BuiltinMethod::new("setPrototypeOf", 2, NativeFunction::ReflectSetPrototypeOf),
];

#[cold]
#[inline(never)]
pub(crate) fn install_reflect(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let reflect_object =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    install_object_methods(&reflect_object, REFLECT_METHODS, env.realm());
    reflect_object.set_to_string_tag("Reflect");
    crate::symbol::define_well_known_to_string_tag(env, &reflect_object, "Reflect");
    install_global_binding(env, global_this, "Reflect", Value::object(reflect_object));
}
