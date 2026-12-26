use crate::{
    JsString, NativeFunction, PropertyKey, RuntimeError, Value, call_function, property_value,
    reflect,
};

#[cold]
#[inline(never)]
pub(super) fn set_last_index(
    receiver: Value,
    value: Value,
    method: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if reflect::ordinary_set(
        receiver.clone(),
        &PropertyKey::String(JsString::from("lastIndex")),
        value,
        receiver,
        env,
    )? {
        Ok(())
    } else {
        Err(RuntimeError::type_error_fmt(format_args!(
            "RegExp.prototype[Symbol.{method}] cannot set lastIndex"
        )))
    }
}

/// ES2025 22.2.7.1 `RegExpExec ( R, S )`.
///
/// Looks up `Get(R, "exec")`. When callable (including callable `Proxy`),
/// invokes `Call(exec, R, « S »)` and enforces an object-or-null return value.
/// Otherwise requires `R` to be an intrinsic RegExp object and delegates to
/// `RegExpBuiltinExec`.
pub(super) fn regexp_exec(
    regexp: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let exec = property_value(regexp.clone(), "exec", env)?;
    if crate::function::is_callable_value(&exec) {
        let result = call_function(exec, regexp, vec![Value::string(input.clone())], env, false)?;
        if matches!(result.view(), crate::ValueView::Null) || result.is_object() {
            return Ok(result);
        }
        return Err(RuntimeError::type_error(
            "RegExp exec must return an object or null",
        ));
    }
    super::native_regexp_prototype_exec(regexp, &[Value::string(input.clone())], env)
}

/// Boolean-only `RegExpExec ( R, S )` used by `RegExp.prototype.test`.
///
/// Preserves the allocation-free `regexp_builtin_exec_test` path when `exec`
/// resolves to this realm's intrinsic `RegExp.prototype.exec` (or is not
/// callable) on a built-in RegExp receiver, while honoring `Get(R, "exec")`,
/// callable `Proxy` overrides, and object-or-null validation identically to
/// [`regexp_exec`].
pub(super) fn regexp_exec_test(
    regexp: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let exec = property_value(regexp.clone(), "exec", env)?;
    if crate::function::is_callable_value(&exec) {
        if matches!(
            exec.view(),
            crate::ValueView::Function(function)
                if function.native_kind() == Some(NativeFunction::RegExpPrototypeExec)
                    && std::rc::Rc::ptr_eq(function.creation_realm(), env.realm())
        ) && let crate::ValueView::Object(object) = regexp.view()
            && super::regexp_data(object).is_some()
        {
            return super::regexp_builtin_exec_test(object, &regexp, input, env);
        }
        let result = call_function(exec, regexp, vec![Value::string(input.clone())], env, false)?;
        return if matches!(result.view(), crate::ValueView::Null) {
            Ok(false)
        } else if result.is_object() {
            Ok(true)
        } else {
            Err(RuntimeError::type_error(
                "RegExp exec must return an object or null",
            ))
        };
    }
    let crate::ValueOwned::Object(object) = regexp.clone().into_owned() else {
        return Err(RuntimeError::type_error(
            "RegExp.prototype.exec requires a RegExp receiver",
        ));
    };
    super::regexp_builtin_exec_test(&object, &regexp, input, env)
}
