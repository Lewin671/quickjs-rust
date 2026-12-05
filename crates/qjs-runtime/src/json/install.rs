use std::collections::HashMap;

use crate::{Function, NativeFunction, ObjectRef, Value, symbol};

pub(crate) fn install_json(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let json_object =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    json_object.set_to_string_tag("JSON");
    symbol::define_well_known_to_string_tag(env, &json_object, "JSON");
    define_json_function(
        env.realm(),
        &json_object,
        "parse",
        2,
        NativeFunction::JsonParse,
    );
    define_json_function(
        env.realm(),
        &json_object,
        "rawJSON",
        1,
        NativeFunction::JsonRawJson,
    );
    define_json_function(
        env.realm(),
        &json_object,
        "isRawJSON",
        1,
        NativeFunction::JsonIsRawJson,
    );
    define_json_function(
        env.realm(),
        &json_object,
        "stringify",
        3,
        NativeFunction::JsonStringify,
    );

    let json_value = Value::object(json_object);
    env.insert_realm("JSON".to_owned(), json_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("JSON".to_owned(), json_value);
    }
}

fn define_json_function(
    realm: &crate::function::Realm,
    object: &ObjectRef,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    object.define_non_enumerable(
        key.to_owned(),
        Value::function(Function::new_native(
            Some(key),
            length,
            native,
            false,
            realm,
        )),
    );
}
