//! Runtime for the Rust QuickJS rewrite.
//!
//! Public values use the opaque [`Value`] handle (8-byte JSC-style NaN-boxed
//! word on 64-bit targets, or a safe 16-byte enum under `--features
//! portable-value`), constructed and inspected through [`Value::undefined`],
//! [`Value::null`], [`Value::boolean`], [`Value::number`], [`Value::string`],
//! [`Value::string_from_utf8`], [`Value::kind`], [`Value::is_undefined`],
//! [`Value::is_null`], [`Value::is_nullish`], [`Value::is_boolean`],
//! [`Value::is_number`], [`Value::is_string`], [`Value::is_bigint`],
//! [`Value::is_symbol`], [`Value::is_object`], [`Value::as_number`],
//! [`Value::as_boolean`], [`Value::as_js_string`], [`Value::into_js_string`],
//! and [`Value::string_to_utf8_lossy`].

use qjs_parser::parse_script;

#[cfg(feature = "agents")]
mod agent;
mod array;
mod array_buffer;
mod async_function;
mod async_generator;
mod atomics;
mod bigint;
mod binding;
mod boolean;
mod builtins;
mod bytecode;
mod context;
mod conversion;
mod data_view;
mod date;
mod diagnostics;
mod disposable_stack;
mod error;
mod finalization_registry;
mod function;
pub(crate) mod gc;
mod generator;
mod global;
mod host;
mod html_dda;
mod iterator;
mod json;
mod map;
mod math;
mod native;
mod number;
mod object;
mod operations;
mod private;
mod promise;
mod property;
mod proxy;
mod reflect;
mod regexp;
mod set;
mod stack_policy;
mod string;
mod symbol;
mod test262_host;
mod typed_array;
mod value;
mod weak_map;
mod weak_ref;
mod weak_set;

mod module;

pub use host::{Realm, Runtime};
pub use module::{
    MapResolver, ModuleResolveError, ModuleResolver, ResolvedModule, eval_module,
    eval_module_with_prelude, module_specifier_code_units, module_specifier_to_utf8_lossy,
};
pub use stack_policy::RuntimeOptions;

use builtins::initialize_builtins;
pub(crate) use conversion::{
    PreferredType, error_value, is_truthy, js_string_to_number, ordinary_to_primitive,
    to_int32_number, to_int32_with_env, to_js_string_value_with_env, to_js_string_with_env,
    to_length_with_env, to_number_with_env, to_primitive_with_env, to_primitive_with_hint,
    to_uint16_with_env, to_uint32_number, to_uint32_with_env,
};
use function::{Function, NativeFunction};
pub(crate) use function::{
    call_field_initializer, call_function, call_function_slice, construct_function,
    ensure_constructor,
};
pub(crate) use property::{
    PropertyKey, array_as_prototype_slot, array_has_own_js_property,
    array_own_js_property_descriptor, array_own_property_descriptor, array_own_property_keys,
    array_own_property_names, array_prototype, constructor_named_prototype,
    function_constructor_as_prototype_slot, function_delete_own_js_property,
    function_delete_own_symbol_property, function_intrinsic_prototype_slot,
    function_own_js_property_descriptor, function_own_property_keys, function_own_property_names,
    function_own_property_symbols, function_own_symbol_property_descriptor, function_prototype,
    function_prototype_chain_js_descriptor, has_property, has_property_key,
    inherited_primitive_prototype_js_descriptor, native_construct_prototype_slot, object_prototype,
    property_value, property_value_key, property_value_key_with_receiver, string_prototype,
    to_property_key_value, value_prototype_slot,
};
pub(crate) use string::string_object_value;
use value::{
    ArrayRef, MapRef, ModuleNamespaceBindings, ObjectRef, Property, Prototype, SetRef,
    array_index_property_key,
};
pub use value::{JsString, StringUnits, Value, ValueKind};
pub(crate) use value::{ValueOwned, ValueView};

#[cfg(feature = "perf-counters")]
pub use diagnostics::reset_counters;
pub use diagnostics::{Counters, counters};

pub use bytecode::{
    Bytecode, CompileError, EvalOutcome, compile_script, compile_script_classified, eval_bytecode,
    eval_bytecode_keep_jobs, eval_bytecode_source,
};

pub(crate) const GLOBAL_THIS_BINDING: &str = "\0global_this";

/// Runtime error.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeError {
    /// Original JavaScript value thrown by a `throw` statement, when available.
    pub(crate) thrown: Option<Box<Value>>,
    /// Human-readable message.
    pub message: String,
}

impl RuntimeError {
    /// Returns the original JavaScript value thrown, when available.
    #[must_use]
    pub fn thrown_value(&self) -> Option<&Value> {
        self.thrown.as_deref()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn interrupted() -> Self {
        Self {
            thrown: None,
            message: stack_policy::INTERRUPTED_ERROR_MESSAGE.to_owned(),
        }
    }

    #[inline]
    pub(crate) fn is_interrupted(&self) -> bool {
        self.thrown.is_none() && self.message == stack_policy::INTERRUPTED_ERROR_MESSAGE
    }
}

/// Evaluation failure stage used by conformance harnesses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalErrorKind {
    /// The parser rejected the source text.
    Parse,
    /// The bytecode compiler rejected a syntactically valid script as an early error.
    Early,
    /// The VM or JavaScript execution raised an error.
    Runtime,
}

impl EvalErrorKind {
    /// Stable lowercase name for script harness output.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Parse => "parse",
            Self::Early => "early",
            Self::Runtime => "runtime",
        }
    }
}

/// Evaluation error with the stage and error constructor that produced it.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalError {
    /// Failure stage.
    pub kind: EvalErrorKind,
    /// Thrown error's `name` property or intrinsic error kind, when known.
    pub error_name: Option<String>,
    /// Original thrown JavaScript value, when available.
    pub(crate) thrown: Option<Box<Value>>,
    /// Human-readable message, in the engine's internal string form: a
    /// surrogate pair built from separate halves may be stored as two escape
    /// sentinels. Use [`EvalError::host_message`] when writing it to a host.
    pub message: String,
}

impl EvalError {
    /// Constructs a parse-stage `SyntaxError`.
    #[must_use]
    pub fn parse(message: impl Into<String>) -> Self {
        Self {
            kind: EvalErrorKind::Parse,
            error_name: Some("SyntaxError".to_owned()),
            thrown: None,
            message: message.into(),
        }
    }

    /// Constructs a runtime-stage `EvalError` from a message string.
    #[must_use]
    pub fn runtime_message(message: impl Into<String>) -> Self {
        Self::from_runtime(RuntimeError {
            thrown: None,
            message: message.into(),
        })
    }

    /// Constructs a runtime-stage `EvalError` from a [`RuntimeError`], extracting
    /// the thrown object's real `.name` property before falling back to message
    /// prefix classification.
    #[must_use]
    pub fn from_runtime(error: RuntimeError) -> Self {
        let error_name = extract_runtime_error_name(&error);
        Self {
            kind: EvalErrorKind::Runtime,
            error_name,
            thrown: error.thrown,
            message: error.message,
        }
    }

    /// Returns the original JavaScript value thrown, when available.
    #[must_use]
    pub fn thrown_value(&self) -> Option<&Value> {
        self.thrown.as_deref()
    }

    /// Returns the ECMAScript error constructor/type name (`"SyntaxError"`,
    /// `"TypeError"`, `"Error"`, `"Test262Error"`, etc.).
    #[must_use]
    pub fn error_type_name(&self) -> &str {
        if matches!(self.kind, EvalErrorKind::Parse | EvalErrorKind::Early) {
            return "SyntaxError";
        }
        self.error_name.as_deref().unwrap_or("Error")
    }

    /// The message as host UTF-8: surrogate pairs recombine and lone
    /// surrogates become U+FFFD, the same boundary rule as String values.
    #[must_use]
    pub fn host_message(&self) -> String {
        self.message.clone()
    }
}

fn extract_runtime_error_name(error: &RuntimeError) -> Option<String> {
    if let Some(crate::ValueView::Object(object)) =
        error.thrown.as_deref().as_ref().map(|v| v.view())
        && let Some(prop) = object.property("name")
        && !prop.is_accessor()
        && let crate::ValueOwned::String(name) = prop.value.into_owned()
        && !name.is_empty()
    {
        return Some(name.to_utf8_lossy());
    }
    let trimmed = error
        .message
        .trim_start_matches("throw statement executed: ");
    for name in [
        "AggregateError",
        "SuppressedError",
        "InternalError",
        "RangeError",
        "ReferenceError",
        "SyntaxError",
        "Test262Error",
        "TypeError",
        "URIError",
        "EvalError",
        "Error",
    ] {
        if trimmed == name
            || trimmed
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with(':'))
        {
            return Some(name.to_owned());
        }
    }
    None
}

/// Evaluates source text through the bytecode VM in a fresh realm and returns
/// the last statement value.
///
/// # Errors
///
/// Returns parser or runtime failures.
pub fn eval(source: &str) -> Result<Value, RuntimeError> {
    eval_classified(source).map_err(|error| RuntimeError {
        thrown: error.thrown,
        message: error.message,
    })
}

/// Evaluates source text with Test262 host hooks installed (internal tests).
#[cfg(test)]
pub(crate) fn eval_test262(source: &str) -> Result<Value, RuntimeError> {
    let runtime = Runtime::new();
    let realm = runtime.main_realm();
    realm.install_test262_host();
    realm.eval(source)
}

/// Evaluates source text and preserves the failure stage for harnesses.
///
/// # Errors
///
/// Returns parser, bytecode compiler, or runtime failures with their stage.
pub fn eval_classified(source: &str) -> Result<Value, EvalError> {
    let script = parse_script(source).map_err(parse_error_to_eval_error)?;
    let bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
    eval_bytecode(&bytecode).map_err(EvalError::from_runtime)
}

/// Evaluates *script*-goal source with a dynamic-import host rooted at
/// `referrer` (e.g. the script's file path), so a dynamic `import()` in the
/// script resolves specifiers through `resolver`. Preserves the failure stage
/// like [`eval_classified`].
///
/// # Errors
///
/// Returns parser, bytecode compiler, or runtime failures with their stage.
pub fn eval_classified_with_resolver(
    source: &str,
    referrer: &str,
    resolver: Box<dyn ModuleResolver>,
) -> Result<Value, EvalError> {
    let script = parse_script(source).map_err(parse_error_to_eval_error)?;
    let bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
    bytecode::eval_bytecode_with_module_resolver(&bytecode, referrer, resolver)
        .map_err(EvalError::from_runtime)
}

/// Evaluates *script*-goal source inside a Test262 `$262.agent` whose
/// `AgentCanSuspend()` is `can_block`. With `can_block` false (the
/// `CanBlockIsFalse` harness flag) `Atomics.wait` throws a `TypeError` instead
/// of suspending. Otherwise identical to [`eval_classified_with_resolver`].
///
/// # Errors
///
/// Returns parser, bytecode compiler, or runtime failures with their stage.
#[cfg(feature = "agents")]
pub fn eval_classified_with_resolver_in_agent(
    source: &str,
    referrer: &str,
    resolver: Box<dyn ModuleResolver>,
    can_block: bool,
) -> Result<Value, EvalError> {
    let script = parse_script(source).map_err(parse_error_to_eval_error)?;
    let bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
    bytecode::eval_bytecode_with_module_resolver_in_agent(&bytecode, referrer, resolver, can_block)
        .map_err(EvalError::from_runtime)
}

/// Evaluates a Test262 worker-agent source string (`$262.agent.start(src)`)
/// with `context` — its shared cluster and broadcast inbox — installed. Runs on
/// the worker's own OS thread.
#[cfg(feature = "agents")]
pub(crate) fn eval_worker_source(
    source: &str,
    context: crate::agent::AgentContextRef,
) -> Result<Value, EvalError> {
    let script = qjs_parser::parse_eval_script(source).map_err(parse_error_to_eval_error)?;
    let bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
    bytecode::eval_bytecode_in_agent_context(&bytecode, context).map_err(EvalError::from_runtime)
}

pub(crate) fn parse_error_to_eval_error(error: qjs_parser::ParseError) -> EvalError {
    if error.is_stack_overflow() {
        return EvalError {
            kind: EvalErrorKind::Runtime,
            error_name: Some("RangeError".to_owned()),
            thrown: None,
            message: format!("RangeError: {}", stack_policy::STACK_OVERFLOW_MESSAGE),
        };
    }
    EvalError::parse(error.message)
}

/// Maps a bytecode-compilation failure to its harness stage. Invalid regexp
/// literals (`/pattern/flags`) are parse-phase errors; stack exhaustion is a
/// runtime `RangeError`; every other compiler rejection is an early error.
pub(crate) fn compile_error_stage(error: CompileError) -> EvalError {
    match error.kind {
        bytecode::CompileErrorKind::StackOverflow => EvalError::from_runtime(error.error),
        bytecode::CompileErrorKind::Parse => EvalError {
            kind: EvalErrorKind::Parse,
            error_name: Some("SyntaxError".to_owned()),
            thrown: None,
            message: error.error.message,
        },
        bytecode::CompileErrorKind::Early => EvalError {
            kind: EvalErrorKind::Early,
            error_name: Some("SyntaxError".to_owned()),
            thrown: None,
            message: error.error.message,
        },
    }
}

/// Evaluates source text without draining the promise job queue.
///
/// # Errors
///
/// Returns parser, bytecode compiler, or runtime failures with their stage.
pub fn eval_keep_jobs(source: &str) -> Result<EvalOutcome, EvalError> {
    let script = parse_script(source).map_err(parse_error_to_eval_error)?;
    let bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
    eval_bytecode_keep_jobs(&bytecode).map_err(EvalError::from_runtime)
}

#[cfg(test)]
mod tests;
