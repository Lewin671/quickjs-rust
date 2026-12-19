use crate::function::NativeCaptures;
use std::collections::HashMap;

use crate::JsString;
use crate::reflect::ordinary_set;
use crate::value::JsStringBuilder;
use crate::{
    ArrayRef, Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    ensure_constructor, error, function_prototype, is_truthy, property_value, property_value_key,
    symbol, to_js_string_with_env, to_length_with_env,
};

mod bytecode;
mod compiler;
mod escape;
mod exec;
mod formatting;
mod match_all;
mod program_cache;
mod symbol_match;
mod symbol_replace;
mod symbol_search;
mod symbol_split;
mod validation;
mod vm;

pub(crate) use escape::native_regexp_escape;
use formatting::canonical_regexp_flags;
pub(crate) use formatting::escape_regexp_source;
pub(crate) use match_all::{native_regexp_prototype_match_all, native_regexp_string_iterator_next};
pub(crate) use program_cache::ProgramCache;
pub(crate) use symbol_match::native_regexp_prototype_match;
pub(crate) use symbol_replace::native_regexp_prototype_replace;
pub(crate) use symbol_search::native_regexp_prototype_search;
pub(crate) use symbol_split::native_regexp_prototype_split;
pub(crate) use validation::validate_regexp_init as validate_regexp_literal;

pub(crate) fn install_regexp(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let regexp_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    regexp_prototype.set_to_string_tag("RegExp");

    let regexp_function =
        Function::new_native(Some("RegExp"), 2, NativeFunction::RegExp, true, env.realm());
    regexp_function.define_property(
        "escape".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("escape"),
            1,
            NativeFunction::RegExpEscape,
            false,
            env.realm(),
        ))),
    );
    regexp_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(regexp_function.clone()),
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::RegExp,
        regexp_prototype.clone(),
    );
    env.realm().initialize_intrinsic_constructor(
        crate::context::IntrinsicConstructor::RegExp,
        regexp_function.clone(),
    );
    regexp_prototype.define_non_enumerable(
        "toString".to_owned(),
        Value::function(Function::new_native(
            Some("toString"),
            0,
            NativeFunction::RegExpPrototypeToString,
            false,
            env.realm(),
        )),
    );
    regexp_prototype.define_non_enumerable(
        "compile".to_owned(),
        Value::function(Function::new_native(
            Some("compile"),
            2,
            NativeFunction::RegExpPrototypeCompile,
            false,
            env.realm(),
        )),
    );
    regexp_prototype.define_non_enumerable(
        "exec".to_owned(),
        Value::function(Function::new_native(
            Some("exec"),
            1,
            NativeFunction::RegExpPrototypeExec,
            false,
            env.realm(),
        )),
    );
    regexp_prototype.define_non_enumerable(
        "test".to_owned(),
        Value::function(Function::new_native(
            Some("test"),
            1,
            NativeFunction::RegExpPrototypeTest,
            false,
            env.realm(),
        )),
    );
    if let Some(symbol) = symbol::search_symbol(env) {
        regexp_prototype.define_symbol_property(
            symbol,
            Property::non_enumerable(Value::function(Function::new_native(
                Some("[Symbol.search]"),
                1,
                NativeFunction::RegExpPrototypeSearch,
                false,
                env.realm(),
            ))),
        );
    }
    symbol_match::install_regexp_prototype_match(env, &regexp_prototype);
    match_all::install_regexp_prototype_match_all(env, &regexp_prototype);
    symbol_replace::install_regexp_prototype_replace(env, &regexp_prototype);
    symbol_split::install_regexp_prototype_split(env, &regexp_prototype);
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "source",
        NativeFunction::RegExpPrototypeSource,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "flags",
        NativeFunction::RegExpPrototypeFlags,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "global",
        NativeFunction::RegExpPrototypeGlobal,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "dotAll",
        NativeFunction::RegExpPrototypeDotAll,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "ignoreCase",
        NativeFunction::RegExpPrototypeIgnoreCase,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "multiline",
        NativeFunction::RegExpPrototypeMultiline,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "sticky",
        NativeFunction::RegExpPrototypeSticky,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "unicode",
        NativeFunction::RegExpPrototypeUnicode,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "hasIndices",
        NativeFunction::RegExpPrototypeHasIndices,
    );
    define_regexp_accessor(
        env.realm(),
        global_this,
        &regexp_prototype,
        "unicodeSets",
        NativeFunction::RegExpPrototypeUnicodeSets,
    );
    regexp_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(regexp_prototype)),
    );
    symbol::define_species_accessor(env, &regexp_function);

    let regexp_value = Value::function(regexp_function);
    env.insert_realm("RegExp".to_owned(), regexp_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("RegExp".to_owned(), regexp_value);
    }
}

fn define_regexp_accessor(
    realm: &crate::function::Realm,
    _global_this: &Value,
    prototype: &ObjectRef,
    name: &str,
    native: NativeFunction,
) {
    let mut getter = Function::new_native(Some(&format!("get {name}")), 0, native, false, realm);
    getter.set_native_captures(NativeCaptures::RegExpPrototype(prototype.clone()));
    prototype.define_property(
        name.to_owned(),
        Property::accessor(Some(Value::function(getter)), None, false, true),
    );
}

pub(crate) fn native_regexp(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let pattern = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let flags_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let pattern_is_regexp = regexp_is_regexp_with_env(pattern.clone(), env)?;
    if !is_construct
        && pattern_is_regexp
        && matches!(flags_value.view(), crate::ValueView::Undefined)
    {
        let pattern_constructor = property_value(pattern.clone(), "constructor", env)?;
        if pattern_constructor.same_value(&Value::function(function.clone())) {
            return Ok(pattern);
        }
    }

    let (raw_p, raw_f) = if let crate::ValueView::Object(re_obj) = (pattern).view()
        && let Some((orig_source, orig_flags)) = re_obj.regexp_slots()
    {
        let f = if matches!(flags_value.view(), crate::ValueView::Undefined) {
            Value::string(orig_flags)
        } else {
            flags_value
        };
        (Value::string(orig_source), f)
    } else if pattern_is_regexp {
        let p = property_value(pattern.clone(), "source", env)?;
        let f = if matches!(flags_value.view(), crate::ValueView::Undefined) {
            property_value(pattern, "flags", env)?
        } else {
            flags_value
        };
        (p, f)
    } else {
        (pattern, flags_value)
    };

    let object = if is_construct {
        match this_value.into_owned() {
            crate::ValueOwned::Object(object) => object,
            _ => ObjectRef::with_prototype_slot(
                HashMap::new(),
                crate::native_construct_prototype_slot(function, env)?,
                env.realm().atoms(),
            ),
        }
    } else {
        ObjectRef::with_prototype_slot(
            HashMap::new(),
            function
                .creation_realm()
                .intrinsic_default_prototype(function.native)
                .or_else(|| function_prototype(function).map(crate::Prototype::Object)),
            env.realm().atoms(),
        )
    };

    let source = if matches!(raw_p.view(), crate::ValueView::Undefined) {
        JsString::default()
    } else {
        to_js_string_with_env(raw_p, env)?
    };
    let flags = if matches!(raw_f.view(), crate::ValueView::Undefined) {
        JsString::default()
    } else {
        to_js_string_with_env(raw_f, env)?
    };
    validate_regexp_init_cached(&source, &flags, env)?;
    define_regexp_data(&object, &source, &flags);
    Ok(Value::object(object))
}

thread_local! {
    /// Shared `lastIndex` key so building a RegExp object costs no key allocation.
    static LAST_INDEX_KEY: std::rc::Rc<str> = "lastIndex".into();
}

pub(crate) fn construct_regexp_from_strings(
    function: &Function,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let Some(crate::ValueView::String(source)) = argument_values.first().as_ref().map(|v| v.view())
    else {
        return None;
    };
    let flags = match argument_values.get(1).as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(flags)) => flags.clone(),
        None | Some(crate::ValueView::Undefined) => JsString::default(),
        Some(_) => return None,
    };
    let realm = function.creation_realm();
    let validated = realm
        .regexp_programs()
        .borrow_mut()
        .is_validated_strings(source, &flags);
    if !validated && let Err(error) = validate_regexp_init_cached(source, &flags, env) {
        return Some(Err(error));
    }
    let mut builder = crate::value::OrderedDataPropertyBuilder::with_capacity(1, realm.atoms());
    LAST_INDEX_KEY.with(|last_index_key| {
        builder.insert_property(
            last_index_key.clone(),
            Property::data(Value::number(0.0), false, true, false),
        );
    });
    let object = builder.finish(
        realm
            .constructor_prototype(crate::context::ConstructorIntrinsic::RegExp)
            .or_else(|| function_prototype(function)),
    );
    object.set_regexp_slots(source.clone(), flags);
    Some(Ok(Value::object(object)))
}

pub(crate) fn regexp_literal_value(
    source: &JsString,
    flags: &JsString,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    validate_regexp_init_cached(source, flags, env)?;
    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::RegExp);
    let object = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    define_regexp_data(&object, source, flags);
    Ok(Value::object(object))
}

pub(crate) fn native_regexp_prototype_compile(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueView::Object(object) = (this_value).view() else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype.compile requires an object receiver".to_owned(),
        });
    };
    if !object.is_regexp_object() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype.compile requires a RegExp receiver".to_owned(),
        });
    }

    let pattern = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let flags_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let (source, flags) = match (pattern).view() {
        crate::ValueView::Object(pattern_object) if pattern_object.is_regexp_object() => {
            if !matches!(flags_value.view(), crate::ValueView::Undefined) {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: flags must be undefined".to_owned(),
                });
            }
            pattern_object.regexp_slots().unwrap_or_default()
        }
        _ => {
            let source = regexp_source(pattern, false, env)?;
            let flags = regexp_flags(Value::undefined(), false, flags_value, env)?;
            (source, flags)
        }
    };
    validate_regexp_init_cached(&source, &flags, env)?;

    define_regexp_data_without_last_index(object, &source, &flags);
    regexp_set_last_index_object(object, 0, env)?;
    Ok(this_value)
}

pub(crate) fn native_regexp_prototype_exec(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.clone().into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp.prototype.exec requires an object receiver".to_owned(),
        });
    };
    let RegexpData {
        source,
        global,
        sticky,
        compile_flags,
        has_indices,
    } = regexp_data(&object).ok_or_else(|| RuntimeError {
        thrown: None,
        message: "RegExp.prototype.exec requires a RegExp receiver".to_owned(),
    })?;
    let input = crate::to_js_string_value_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let stateful = global || sticky;
    let last_index = regexp_last_index(&this_value, env)?;
    let start = if stateful { last_index } else { 0 };

    let stack_window = env.runtime.stack_policy().active_stack_window();
    let (program, mut scratch) = {
        let mut cache = env.realm().regexp_programs().borrow_mut();
        let program = cache.program(&source, compile_flags, stack_window)?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };
    let match_result = vm::exec_match(
        &program,
        &input,
        start,
        sticky,
        &mut scratch,
        Some(env.runtime.stack_policy.as_ref()),
    );
    env.realm()
        .regexp_programs()
        .borrow_mut()
        .put_scratch(scratch);
    let match_result = match_result?;

    let Some(match_result) = match_result else {
        if stateful {
            regexp_set_last_index_object(&object, 0, env)?;
        }
        return Ok(Value::null());
    };
    if stateful {
        regexp_set_last_index_object(&object, match_result.end, env)?;
    }
    Ok(regexp_match_array(
        env.realm(),
        &input,
        match_result,
        program.group_names(),
        has_indices,
        env.realm().atoms(),
    ))
}

pub(crate) fn native_regexp_prototype_to_string(this_value: Value) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp.prototype.toString requires an object receiver".to_owned(),
        });
    };
    let (source, flags) = object
        .regexp_slots()
        .map(|(source, flags)| {
            (
                escape_regexp_source(&source),
                canonical_regexp_flags(&flags),
            )
        })
        .unwrap_or_else(|| (JsString::default(), JsString::default()));
    let mut out = JsStringBuilder::with_capacity(source.len_units() + flags.len_units() + 2);
    out.push_ascii_byte(b'/');
    out.push_js_string(&source);
    out.push_ascii_byte(b'/');
    out.push_js_string(&flags);
    Ok(Value::string(out.finish()))
}

fn regexp_builtin_exec_test(
    object: &ObjectRef,
    this_value: &Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let RegexpData {
        source,
        global,
        sticky,
        compile_flags,
        ..
    } = regexp_data(object).ok_or_else(|| RuntimeError {
        thrown: None,
        message: "TypeError: RegExp.prototype.exec requires a RegExp receiver".to_owned(),
    })?;
    let stateful = global || sticky;
    let last_index = regexp_last_index(this_value, env)?;
    let start = if stateful { last_index } else { 0 };

    let stack_window = env.runtime.stack_policy().active_stack_window();
    let (program, mut scratch) = {
        let mut cache = env.realm().regexp_programs().borrow_mut();
        let program = cache.program(&source, compile_flags, stack_window)?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };
    let match_result = vm::exec_test(
        &program,
        input,
        start,
        sticky,
        &mut scratch,
        Some(env.runtime.stack_policy.as_ref()),
    );
    env.realm()
        .regexp_programs()
        .borrow_mut()
        .put_scratch(scratch);
    let match_result = match_result?;

    let Some((_, end)) = match_result else {
        if stateful {
            regexp_set_last_index_object(object, 0, env)?;
        }
        return Ok(false);
    };
    if stateful {
        regexp_set_last_index_object(object, end, env)?;
    }
    Ok(true)
}

pub(crate) fn native_regexp_prototype_test(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype.test requires an object receiver".to_owned(),
        });
    }
    let input = crate::to_js_string_value_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(exec::regexp_exec_test(
        this_value, &input, env,
    )?))
}

/// Callback-free in-place `RegExp.prototype.test` fast path for
/// `eval_fast_native_in_place`. Falls back (`None`) on non-RegExp receivers,
/// overridden/non-intrinsic `exec`, non-standard prototypes, non-string
/// inputs, accessor/missing/out-of-range/non-writable `lastIndex`,
/// compilation/match errors, or pending interrupts.
pub(crate) fn fast_regexp_prototype_test_in_realm(
    this_val: &Value,
    args: &[Value],
    realm: &crate::function::Realm,
) -> Option<Value> {
    let object = this_val.as_object()?;
    let RegexpData {
        source,
        global,
        sticky,
        compile_flags,
        ..
    } = regexp_data(object)?;
    let regexp_proto = realm.constructor_prototype(crate::context::ConstructorIntrinsic::RegExp)?;
    if !object.prototype_is_object_ptr(&regexp_proto) || object.has_own_property("exec") {
        return None;
    }
    match regexp_proto.own_data_property_read("exec") {
        crate::value::OwnDataPropertyRead::Data(exec)
            if matches!(
                exec.view(),
                crate::ValueView::Function(function)
                    if function.native_kind() == Some(NativeFunction::RegExpPrototypeExec)
            ) => {}
        _ => return None,
    }
    let input = args.first().and_then(Value::as_js_string)?;
    let last_index_num = match object.own_data_property_read("lastIndex") {
        crate::value::OwnDataPropertyRead::Data(v) => v.as_number()?,
        _ => return None,
    };
    let stateful = global || sticky;
    let start = if !stateful || last_index_num.is_nan() || last_index_num <= 0.0 {
        0
    } else if last_index_num.is_finite() && last_index_num <= 9_007_199_254_740_991.0 {
        last_index_num.trunc() as usize
    } else {
        return None;
    };

    let stack_window = realm.group().stack_policy().active_stack_window();
    let (program, mut scratch) = {
        let mut cache = realm.regexp_programs().try_borrow_mut().ok()?;
        let program = cache.program(&source, compile_flags, stack_window).ok()?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };
    let match_result = vm::exec_test(
        &program,
        input,
        start,
        sticky,
        &mut scratch,
        Some(realm.group().stack_policy().as_ref()),
    );
    realm.regexp_programs().borrow_mut().put_scratch(scratch);
    let match_result = match_result.ok()?;

    if stateful {
        let next_idx = match_result.map_or(0, |(_, end)| end);
        if !matches!(
            object.write_existing_own_data_property("lastIndex", &Value::number(next_idx as f64)),
            crate::value::OwnDataPropertyWrite::Written
        ) {
            return None;
        }
    }
    Some(Value::boolean(match_result.is_some()))
}

#[derive(Clone, Copy)]
enum RegExpSlotField {
    Source,
    Flags,
}

pub(crate) fn native_regexp_prototype_source(
    function: &Function,
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = regexp_accessor_data(function, &this_value, env, RegExpSlotField::Source, "(?:)")?;
    Ok(Value::string(escape_regexp_source(&source)))
}

pub(crate) fn native_regexp_prototype_flags(
    function: &Function,
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_regexp_accessor_object_receiver(&this_value) {
        return Err(regexp_receiver_error(function));
    }
    let mut flags = Vec::with_capacity(8);
    for (name, flag) in [
        ("hasIndices", b'd'),
        ("global", b'g'),
        ("ignoreCase", b'i'),
        ("multiline", b'm'),
        ("dotAll", b's'),
        ("unicode", b'u'),
        ("unicodeSets", b'v'),
        ("sticky", b'y'),
    ] {
        if is_truthy(&property_value(this_value.clone(), name, env)?) {
            flags.push(flag);
        }
    }
    Ok(Value::string(JsString::from_latin1(flags)))
}

pub(crate) fn native_regexp_prototype_flag(
    function: &Function,
    this_value: Value,
    env: &crate::context::Context<'_>,
    flag: char,
) -> Result<Value, RuntimeError> {
    let flags = regexp_accessor_data(function, &this_value, env, RegExpSlotField::Flags, "")?;
    if flags.is_empty() && is_regexp_prototype_value_for_accessor(function, &this_value, env) {
        return Ok(Value::undefined());
    }
    Ok(Value::boolean(
        flag.is_ascii() && flags.contains_ascii(flag as u8),
    ))
}

pub(crate) fn default_regexp_source_accessor_value(
    object: &ObjectRef,
    key: &str,
    env: &crate::context::Context<'_>,
) -> Option<Value> {
    if key != "source" || object.own_property(key).is_some() {
        return None;
    }
    let (source, _) = object.regexp_slots()?;
    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::RegExp)?;
    let descriptor = prototype.own_property("source")?;
    match descriptor.getter().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Function(getter))
            if getter.native_kind() == Some(NativeFunction::RegExpPrototypeSource) =>
        {
            Some(Value::string(escape_regexp_source(&source)))
        }
        _ => None,
    }
}

fn regexp_accessor_data(
    function: &Function,
    this_value: &Value,
    env: &crate::context::Context<'_>,
    field: RegExpSlotField,
    prototype_value: &str,
) -> Result<JsString, RuntimeError> {
    if !is_regexp_accessor_object_receiver(this_value) {
        return Err(regexp_receiver_error(function));
    };
    let crate::ValueView::Object(object) = (this_value).view() else {
        unreachable!("RegExp accessor receiver object was checked above")
    };
    if let Some((source, flags)) = object.regexp_slots() {
        return Ok(match field {
            RegExpSlotField::Source => source,
            RegExpSlotField::Flags => flags,
        });
    }
    if is_regexp_prototype_value_for_accessor(function, this_value, env) {
        return Ok(JsString::from(prototype_value));
    }
    Err(regexp_receiver_error(function))
}

fn is_regexp_accessor_object_receiver(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::Object(object) if !symbol::is_symbol_primitive(object))
}

fn is_regexp_prototype_value(value: &Value, env: &crate::context::Context<'_>) -> bool {
    let crate::ValueView::Object(object) = value.view() else {
        return false;
    };
    env.realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::RegExp)
        .is_some_and(|prototype| object.ptr_eq(&prototype))
}

fn is_regexp_prototype_value_for_accessor(
    function: &Function,
    value: &Value,
    env: &crate::context::Context<'_>,
) -> bool {
    let crate::ValueView::Object(object) = value.view() else {
        return false;
    };
    if let NativeCaptures::RegExpPrototype(prototype) = function.native_captures() {
        return object.ptr_eq(prototype);
    }
    is_regexp_prototype_value(value, env)
}

fn regexp_receiver_error(function: &Function) -> RuntimeError {
    const MESSAGE: &str = "RegExp prototype accessor requires a RegExp receiver";
    RuntimeError {
        thrown: regexp_receiver_error_value(function, MESSAGE).map(Box::new),
        message: format!("TypeError: {MESSAGE}"),
    }
}

fn regexp_receiver_error_value(function: &Function, message: &str) -> Option<Value> {
    error::intrinsic_error_from_creation(
        function.creation_context(),
        crate::context::ErrorKind::TypeError,
        message,
    )
}

fn define_regexp_data(object: &ObjectRef, source: &JsString, flags: &JsString) {
    define_regexp_data_without_last_index(object, source, flags);
    object.define_property(
        "lastIndex".to_owned(),
        Property::data(Value::number(0.0), false, true, false),
    );
}

fn define_regexp_data_without_last_index(object: &ObjectRef, source: &JsString, flags: &JsString) {
    object.set_regexp_slots(source.clone(), flags.clone());
}

fn regexp_source(
    pattern: Value,
    pattern_is_regexp: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    if pattern_is_regexp {
        return to_js_string_with_env(property_value(pattern, "source", env)?, env);
    }
    match pattern.into_owned() {
        crate::ValueOwned::Undefined => Ok(JsString::from("(?:)")),
        crate::ValueOwned::Object(object) => {
            if let Some((source, _)) = object.regexp_slots() {
                Ok(source)
            } else {
                to_js_string_with_env(Value::object(object), env)
            }
        }
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)
        }
    }
}

fn regexp_flags(
    pattern: Value,
    pattern_is_regexp: bool,
    flags_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    match flags_value.into_owned() {
        crate::ValueOwned::Undefined if pattern_is_regexp => {
            to_js_string_with_env(property_value(pattern, "flags", env)?, env)
        }
        crate::ValueOwned::Undefined => Ok(JsString::default()),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)
        }
    }
}

pub(crate) fn regexp_is_global(value: &Value) -> bool {
    let crate::ValueView::Object(object) = value.view() else {
        return false;
    };
    regexp_flags_contains(object, b'g')
}

pub(crate) fn regexp_is_regexp(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::Object(object) if object.is_regexp_object())
}

pub(crate) fn regexp_is_regexp_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let is_object = matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    );
    if !is_object {
        return Ok(false);
    }
    if let Some(symbol) = symbol::match_symbol(env) {
        let matcher = property_value_key(value.clone(), &PropertyKey::Symbol(symbol), env)?;
        if !matches!(matcher.view(), crate::ValueView::Undefined) {
            return Ok(is_truthy(&matcher));
        }
    }
    Ok(regexp_is_regexp(&value))
}

pub(crate) fn regexp_set_last_index(value: &Value, index: usize) {
    if let crate::ValueView::Object(object) = value.view()
        && object.is_regexp_object()
    {
        object.set("lastIndex".to_owned(), Value::number(index as f64));
    }
}

pub(crate) fn native_regexp_global_match(
    regexp: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    regexp_set_last_index(&regexp, 0);
    let unicode = matches!((regexp).view(), crate::ValueView::Object(obj) if regexp_flags_contains(obj, b'u') || regexp_flags_contains(obj, b'v'));
    let mut matches = Vec::new();
    loop {
        let result =
            native_regexp_prototype_exec(regexp.clone(), &[Value::string(input.clone())], env)?;
        let crate::ValueOwned::Array(array) = result.into_owned() else {
            break;
        };
        let Some(crate::ValueOwned::String(matched)) = array.get(0).map(crate::Value::into_owned)
        else {
            break;
        };
        let empty = matched.is_empty();
        matches.push(Value::string(matched));
        if empty {
            let last = regexp_last_index_value(&regexp, env)?;
            let next = crate::string::advance_js_string_index(input, last, unicode);
            regexp_set_last_index(&regexp, next);
        }
    }

    if matches.is_empty() {
        Ok(Value::null())
    } else {
        Ok(Value::array(ArrayRef::new(env.realm(), matches)))
    }
}

struct RegexpData {
    source: JsString,
    global: bool,
    sticky: bool,
    compile_flags: bytecode::RegExpFlags,
    has_indices: bool,
}

fn regexp_data(object: &ObjectRef) -> Option<RegexpData> {
    let (source, flags) = object.regexp_slots()?;
    let has = |flag: u8| flags.contains_ascii(flag);
    let compile_flags =
        bytecode::RegExpFlags::new(has(b'i'), has(b'm'), has(b's'), has(b'u'), has(b'v'));
    Some(RegexpData {
        global: has(b'g'),
        sticky: has(b'y'),
        compile_flags,
        has_indices: has(b'd'),
        source,
    })
}

fn regexp_flags_contains(object: &ObjectRef, flag: u8) -> bool {
    object
        .regexp_slots()
        .is_some_and(|(_, flags)| flags.contains_ascii(flag))
}

pub(super) fn regexp_species_constructor(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let default_constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::RegExp)
        .map(Value::function)
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "RegExp constructor is not available".to_owned(),
        })?;
    let constructor = property_value(value, "constructor", env)?;
    if matches!(constructor.view(), crate::ValueView::Undefined) {
        return Ok(default_constructor);
    }
    let is_object = match (constructor).view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_) => true,
        _ => false,
    };
    if !is_object {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp species constructor must be an object".to_owned(),
        });
    }
    let Some(species_symbol) = symbol::species_symbol(env) else {
        return Ok(default_constructor);
    };
    let species = property_value_key(constructor, &PropertyKey::Symbol(species_symbol), env)?;
    if matches!(
        species.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Ok(default_constructor);
    }
    ensure_constructor(&species)?;
    Ok(species)
}

fn regexp_last_index(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    to_length_with_env(property_value(value.clone(), "lastIndex", env)?, env)
}

fn regexp_last_index_value(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    regexp_last_index(value, env)
}

fn regexp_set_last_index_object(
    object: &ObjectRef,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if matches!(
        object.write_existing_own_data_property("lastIndex", &Value::number(index as f64)),
        crate::value::OwnDataPropertyWrite::Written
    ) {
        return Ok(());
    }
    let receiver = Value::object(object.clone());
    let key = PropertyKey::String(JsString::from("lastIndex"));
    if !ordinary_set(
        receiver.clone(),
        &key,
        Value::number(index as f64),
        receiver,
        env,
    )? {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype.exec cannot set lastIndex".to_owned(),
        });
    }
    Ok(())
}

fn regexp_match_array(
    realm: &crate::function::Realm,
    input: &JsString,
    match_result: vm::RegexpMatch,
    group_names: &[Option<JsString>],
    has_indices: bool,
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    let captures = match_result.captures;
    let mut values = Vec::with_capacity(1 + captures.len());
    values.push(Value::string(
        input.slice_units(match_result.start, match_result.end),
    ));
    values.extend(captures.iter().map(|capture| {
        capture
            .map(|(start, end)| Value::string(input.slice_units(start, end)))
            .unwrap_or(Value::undefined())
    }));
    let result = ArrayRef::new(realm, values);
    result.set_property("index".to_owned(), Value::number(match_result.start as f64));
    result.set_property("input".to_owned(), Value::string(input.clone()));
    result.set_property(
        "groups".to_owned(),
        regexp_groups_object(input, &captures, group_names, domain),
    );
    if has_indices {
        result.set_property(
            "indices".to_owned(),
            regexp_indices_array(
                realm,
                (match_result.start, match_result.end),
                &captures,
                group_names,
                domain,
            ),
        );
    }
    Value::array(result)
}

fn regexp_indices_array(
    realm: &crate::function::Realm,
    whole: (usize, usize),
    captures: &[Option<(usize, usize)>],
    group_names: &[Option<JsString>],
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    let mut entries = Vec::with_capacity(1 + captures.len());
    entries.push(index_pair_value(realm, Some(whole)));
    entries.extend(
        captures
            .iter()
            .map(|capture| index_pair_value(realm, *capture)),
    );
    let indices = ArrayRef::new(realm, entries);

    let groups = if group_names.is_empty() {
        Value::undefined()
    } else {
        let object = ObjectRef::with_prototype(HashMap::new(), None, domain);
        for (capture_index, name) in group_names.iter().enumerate() {
            let Some(name) = name else { continue };
            let value = index_pair_value(realm, captures.get(capture_index).copied().flatten());
            object.define_js_property(name, Property::enumerable(value));
        }
        Value::object(object)
    };
    indices.set_property("groups".to_owned(), groups);
    Value::array(indices)
}

fn index_pair_value(realm: &crate::function::Realm, range: Option<(usize, usize)>) -> Value {
    let Some((start, end)) = range else {
        return Value::undefined();
    };
    Value::array(ArrayRef::new(
        realm,
        vec![Value::number(start as f64), Value::number(end as f64)],
    ))
}

pub(super) fn regexp_groups_object(
    input: &JsString,
    captures: &[Option<(usize, usize)>],
    group_names: &[Option<JsString>],
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    if group_names.is_empty() {
        return Value::undefined();
    }
    let groups = ObjectRef::with_prototype(HashMap::new(), None, domain);
    for (capture_index, name) in group_names.iter().enumerate() {
        let Some(name) = name else { continue };
        let value = captures
            .get(capture_index)
            .copied()
            .flatten()
            .map(|(start, end)| Value::string(input.slice_units(start, end)))
            .unwrap_or(Value::undefined());
        groups.define_js_property(name, Property::enumerable(value));
    }
    Value::object(groups)
}

pub(super) fn unmodified_native_regexp(
    regexp: &Value,
    env: &crate::context::Context<'_>,
) -> Option<(ObjectRef, JsString, JsString)> {
    const FLAG_GETTERS: &[(&str, NativeFunction)] = &[
        ("hasIndices", NativeFunction::RegExpPrototypeHasIndices),
        ("global", NativeFunction::RegExpPrototypeGlobal),
        ("ignoreCase", NativeFunction::RegExpPrototypeIgnoreCase),
        ("multiline", NativeFunction::RegExpPrototypeMultiline),
        ("dotAll", NativeFunction::RegExpPrototypeDotAll),
        ("unicode", NativeFunction::RegExpPrototypeUnicode),
        ("unicodeSets", NativeFunction::RegExpPrototypeUnicodeSets),
        ("sticky", NativeFunction::RegExpPrototypeSticky),
    ];

    let crate::ValueView::Object(object) = regexp.view() else {
        return None;
    };
    let (source, flags) = object.regexp_slots()?;

    let last_index = object.own_property("lastIndex")?;
    if last_index.is_accessor() || !last_index.writable {
        return None;
    }

    let crate::Prototype::Object(prototype) = object.prototype_slot()? else {
        return None;
    };
    let realm_prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::RegExp)?;
    if !prototype.ptr_eq(&realm_prototype) {
        return None;
    }

    let match_symbol = symbol::match_symbol(env)?;
    if object.has_own_property("constructor")
        || object.has_own_property("exec")
        || object.has_own_property("flags")
        || object.has_own_symbol_property(&match_symbol)
    {
        return None;
    }
    for &(flag_name, _) in FLAG_GETTERS {
        if object.has_own_property(flag_name) {
            return None;
        }
    }

    let exec = prototype.own_property("exec")?;
    if exec.is_accessor()
        || !matches!(
            exec.value.view(),
            crate::ValueView::Function(function)
                if function.native_kind() == Some(NativeFunction::RegExpPrototypeExec)
        )
    {
        return None;
    }

    let realm_ctor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::RegExp)?;
    let proto_ctor = prototype.own_property("constructor")?;
    if proto_ctor.is_accessor()
        || !matches!(
            proto_ctor.value.view(),
            crate::ValueView::Function(function) if function.ptr_eq(&realm_ctor)
        )
    {
        return None;
    }

    let species_symbol = symbol::species_symbol(env)?;
    let species = realm_ctor.own_symbol_property(&species_symbol)?;
    if !species.is_accessor()
        || !matches!(
            species.getter().map(Value::view),
            Some(crate::ValueView::Function(function))
                if function.native_kind() == Some(NativeFunction::SpeciesGetter)
        )
    {
        return None;
    }

    let proto_match = prototype.own_symbol_property(&match_symbol)?;
    if proto_match.is_accessor()
        || !matches!(
            proto_match.value.view(),
            crate::ValueView::Function(function)
                if function.native_kind() == Some(NativeFunction::RegExpPrototypeMatch)
        )
    {
        return None;
    }

    let proto_flags = prototype.own_property("flags")?;
    if !proto_flags.is_accessor()
        || !matches!(
            proto_flags.getter().map(Value::view),
            Some(crate::ValueView::Function(function))
                if function.native_kind() == Some(NativeFunction::RegExpPrototypeFlags)
        )
    {
        return None;
    }

    for &(flag_name, expected_getter) in FLAG_GETTERS {
        let prop = prototype.own_property(flag_name)?;
        if !prop.is_accessor()
            || !matches!(
                prop.getter().map(Value::view),
                Some(crate::ValueView::Function(function))
                    if function.native_kind() == Some(expected_getter)
            )
        {
            return None;
        }
    }

    Some((object.clone(), source, flags))
}

fn validate_regexp_init_cached(
    source: &JsString,
    flags: &JsString,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if env
        .realm()
        .regexp_programs()
        .borrow()
        .is_validated(source, flags)
    {
        return Ok(());
    }
    validation::validate_regexp_init_with_stack_window(
        source,
        flags,
        env.runtime.stack_policy().active_stack_window(),
    )?;
    env.realm()
        .regexp_programs()
        .borrow_mut()
        .mark_validated(source, flags);
    Ok(())
}
