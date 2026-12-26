//! The bytecode subsystem: a 5-layer pipeline from AST to register execution.
//!
//! 1. **Compiler (`compiler/`)**: AST to ephemeral stack `Op`s, plus scope,
//!    binding, reference, upvalue, and protected-region analysis (`binding_plan`,
//!    `binding_boundaries`, `upvalue_resolver`, `reference_plan`, `try_regions`).
//! 2. **IR (`ir/`)**: `Bytecode`, stack `Op`s, `FrameTemplate`, compact 12-byte
//!    `RegCode`, and per-domain property-name linking (`linked_code`).
//! 3. **Lowerer (`lower/`)**: worklist abstract-interpretation stack verifier
//!    and basic-block operand-resolving register bytecode lowerer (`reg_lower`).
//! 4. **Inline Caches (`ic/`)**: monomorphic/polymorphic property caches
//!    (`named_property_cache`), global binding caches (`global_binding_cache`),
//!    and `for..in` key-enumeration caches (`enumerate_keys_cache`).
//! 5. **VM (`vm.rs`, `vm/`, `frame_bank.rs`, `frame_stack.rs`, `vm_support/`)**:
//!    the single concrete `Vm` with contiguous `FrameStorage`, pinned hot
//!    dispatch loops in `vm/` + `frame_stack.rs`, and non-hot execution helpers
//!    in `vm_support/`.

// Layer 1: AST-to-IR compiler and semantic scope/binding/region analysis.
mod compiler;
use compiler::{
    binding as compiler_binding, binding_boundaries, binding_captures, binding_plan,
    binding_writes, lexical as compiler_lexical, params as compiler_params, reference_admission,
    reference_plan, regions as compiler_regions, try_regions, try_stmt as compiler_try,
    upvalue_resolver, util, values as compiler_values,
};

// Layer 2: Stack IR, Bytecode, RegCode, and per-domain property-name linking.
mod ir;
use ir::{class as ir_class, linked_code, names as ir_names, reg_code};

// Layer 3: Stack verifier and register bytecode lowerer.
mod lower;
use lower as reg_lower;

// Layer 4: Inline caches.
mod ic;
pub(crate) use ic::named_property_cache;
use ic::{enumerate_keys_cache, global_binding_cache};

// Layer 5: Hot VM core (canonical module paths preserved) + runtime support.
pub(crate) mod frame_bank;
mod frame_stack;
mod vm;
pub(crate) use vm::ActiveFrameCache;
pub(crate) use vm::callback_session::{
    CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop,
};
pub(crate) use vm::promoted_globals::PromotedExtraSlot;
pub(crate) use vm::to_int32_fast;

mod vm_support;
pub(crate) use vm_support::iter_fast as vm_iter_fast;
use vm_support::{
    bindings as vm_bindings, call as vm_call, call_fast as vm_call_fast, class as vm_class,
    class_region as vm_class_region, dispose as vm_dispose, fast_native as vm_fast_native,
    frame_bindings as vm_frame_bindings, frame_pool, frame_program, generator as vm_generator,
    import as vm_import, iter as vm_iter, jobs as vm_jobs, literals as vm_literals,
    module as vm_module, ops as vm_ops, private as vm_private, props as vm_props,
    result as vm_result, scopes as vm_scopes, set as vm_set, string_append as vm_string_append,
    try_ops as vm_try,
};

use qjs_ast::{FunctionParams, Script};
use qjs_parser::parse_script;

use crate::{RuntimeError, Value};

pub use ir::Bytecode;
pub(crate) use ir::CachedTemplate;
pub(crate) use ir_class::ClassDefinition;
pub(crate) use linked_code::{BoundDomainCaches, IcDomainGuard};
pub(crate) use vm_class::install_field_value;
pub(crate) use vm_generator::{
    AsyncRunOutcome, GeneratorOutcome, GeneratorState, Resume, SuspendedActivation,
    is_suspended_at_plain_yield, prepare_suspended_start, resume_async_activation,
    resume_generator, run_async_activation_from_start, run_async_start, start_suspended_at_body,
    store_suspended_activation, take_suspended_activation,
};
pub(crate) use vm_iter::sync_iterator_for_value;
pub(crate) use vm_private::apply_instance_private_element;
pub(crate) use vm_props::fast_number_binary_numbers;
pub(crate) use vm_result::FunctionBytecodeResult;
pub(crate) use vm_set::{
    set_property as set_object_property, set_property_key as set_object_property_key,
};
pub(crate) use vm_string_append::concat_primitives;

pub(crate) fn delete_object_property(
    object: Value,
    key: &crate::PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match (vm_props::delete_property_key(object, key, env)?).into_owned() {
        crate::ValueOwned::Boolean(deleted) => Ok(deleted),
        _ => unreachable!("property deletion must return a Boolean value"),
    }
}

/// Compiles an AST script into runtime bytecode.
///
/// # Errors
///
/// Returns an error for syntax currently outside the bytecode compiler subset.
pub fn compile_script(script: &Script) -> Result<Bytecode, RuntimeError> {
    compiler::compile_script(script).map_err(|error| error.error)
}

pub(crate) fn compile_direct_eval_script_with_stack_window(
    script: &Script,
    strict: bool,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, RuntimeError> {
    compiler::compile_direct_eval_script_with_stack_window(script, strict, stack_window)
}

/// Whether a direct-eval compilation can safely serve as a reusable blueprint.
///
/// Declaration-bearing sources mutate eval-instantiation metadata per caller;
/// nested function/class bodies and template literals carry per-evaluation
/// identity state. Keep those paths freshly compiled until they have their own
/// deep-clone representation.
pub(crate) fn direct_eval_bytecode_is_cacheable(bytecode: &Bytecode) -> bool {
    bytecode.hoisted_local_names().next().is_none()
        && bytecode.eval_lexical_local_names().next().is_none()
        && !bytecode.creates_closures()
        && bytecode.reg_code.templates.is_empty()
}

/// Classification of a bytecode compilation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompileErrorKind {
    /// Statically invalid `/pattern/flags` regexp literal (parse phase).
    Parse,
    /// Early error or syntax outside the bytecode compiler subset.
    Early,
    /// Native stack window exhausted during compilation (`RangeError`).
    StackOverflow,
}

/// A bytecode-compilation failure tagged with the stage a conformance harness
/// should attribute it to.
#[derive(Clone, Debug, PartialEq)]
pub struct CompileError {
    /// The underlying compiler error.
    pub error: RuntimeError,
    /// Typed classification of this compilation failure.
    pub kind: CompileErrorKind,
}

/// Compiles an AST script, preserving whether the failure is a parse-phase
/// error (an invalid regexp literal) for stage-sensitive harnesses.
///
/// # Errors
///
/// Returns a [`CompileError`] for syntax outside the bytecode compiler subset
/// or for a statically invalid regexp literal.
pub fn compile_script_classified(script: &Script) -> Result<Bytecode, CompileError> {
    compiler::compile_script(script)
}

pub(crate) fn compile_script_classified_with_stack_window(
    script: &Script,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, CompileError> {
    compiler::compile_script_with_stack_window(script, stack_window)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_function_body_with_source_and_stack_window(
    params: &FunctionParams,
    body: &[qjs_ast::Stmt],
    strict: bool,
    is_generator: bool,
    is_async: bool,
    source: &std::rc::Rc<str>,
    source_is_wtf16: bool,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, RuntimeError> {
    let mut compiler = compiler::Compiler::function_compiler(strict, is_generator && is_async);
    compiler.is_generator = is_generator;
    compiler.stack_window = stack_window;
    compiler.set_source(source.clone(), source_is_wtf16);
    compiler.compile_function(params, body)
}

pub(crate) fn eval_function_bytecode(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
    upvalues: Vec<crate::function::BindingCell>,
    with_stack: Vec<Value>,
    persist_global_lexicals: bool,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> FunctionBytecodeResult {
    vm::eval_function_bytecode(
        bytecode,
        env,
        runtime,
        upvalues,
        with_stack,
        persist_global_lexicals,
        call_inputs,
    )
}

pub(crate) fn eval_call_bytecode(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
    upvalues: Vec<crate::function::BindingCell>,
    with_stack: Vec<Value>,
    direct_call_slots: Option<DirectCallSlots<'_>>,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> Result<Value, RuntimeError> {
    vm::eval_call_bytecode(
        bytecode,
        env,
        runtime,
        upvalues,
        with_stack,
        direct_call_slots,
        call_inputs,
    )
}

#[inline(always)]
pub(crate) fn frame_call_plan_if_admitted(func: &crate::Function, argc: usize) -> Option<u16> {
    vm_call_fast::frame_call_plan_if_admitted_for_argc(func, argc)
}

#[inline(always)]
pub(crate) fn frame_construct_plan_if_admitted(func: &crate::Function, argc: usize) -> Option<u16> {
    vm_call_fast::frame_construct_plan_if_admitted_for_argc(func, argc)
}

pub(crate) fn eval_shared_stack_direct_leaf(
    callee: Value,
    this_value: Value,
    target: Option<Value>,
    arguments: &[Value],
    runtime: &mut crate::context::RuntimeServices,
    call_plan: u16,
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    vm::eval_shared_stack_direct_leaf(
        callee,
        this_value,
        target,
        arguments,
        runtime,
        call_plan,
        is_construct,
    )
}

/// The immutable source of received-upvalue cells for a slot-seeded call.
///
/// User functions retain their upvalue vector for their whole lifetime. A
/// direct frame that statically only reads those cells can keep one `Function`
/// handle instead of allocating a local-sized option vector and cloning every
/// cell handle. Function literals without an allocated `Function` retain the
/// ordinary slice representation.
#[derive(Clone, Copy)]
pub(crate) enum DirectCallUpvalues<'a> {
    Function(&'a crate::Function),
}

impl<'a> DirectCallUpvalues<'a> {
    pub(crate) fn as_slice(self) -> &'a [crate::function::BindingCell] {
        match self {
            Self::Function(function) => &function.upvalues,
        }
    }

    pub(crate) fn function(self) -> Option<&'a crate::Function> {
        match self {
            Self::Function(function) => Some(function),
        }
    }
}

pub(crate) struct DirectCallSlots<'a> {
    pub(crate) parameter_slots: &'a [usize],
    pub(crate) arguments: &'a [Value],
    pub(crate) upvalues: DirectCallUpvalues<'a>,
    pub(crate) realm_upvalue_slots: u128,
}

/// Compiles and evaluates source text through the bytecode VM.
///
/// # Errors
///
/// Returns parser, compiler, or VM runtime failures.
pub fn eval_bytecode_source(source: &str) -> Result<Value, RuntimeError> {
    let script = parse_script(source).map_err(|error| RuntimeError {
        thrown: None,
        message: error.message,
    })?;
    let bytecode = compile_script(&script)?;
    eval_bytecode(&bytecode)
}

/// Evaluates compiled bytecode, draining the promise job queue before
/// returning the script completion value.
///
/// # Errors
///
/// Returns runtime failures or malformed bytecode failures.
pub fn eval_bytecode(bytecode: &Bytecode) -> Result<Value, RuntimeError> {
    vm::eval_bytecode(bytecode)
}

pub(crate) fn eval_bytecode_in_realm(
    bytecode: &Bytecode,
    realm: &crate::function::Realm,
    runtime: &mut crate::context::RuntimeServices,
    module_host: Option<crate::module::ModuleHostRef>,
) -> Result<Value, RuntimeError> {
    vm::eval_bytecode_in_realm(bytecode, realm, runtime, module_host)
}

/// Evaluates compiled script bytecode with a dynamic-import host installed on
/// its environment, so a dynamic `import()` in the script resolves and loads
/// modules through `resolver`. Drains the promise job queue (including any
/// import jobs) before returning the completion value.
///
/// # Errors
///
/// Returns runtime failures or malformed bytecode failures.
pub fn eval_bytecode_with_module_resolver(
    bytecode: &Bytecode,
    referrer: &str,
    resolver: Box<dyn crate::ModuleResolver>,
) -> Result<Value, RuntimeError> {
    vm_import::eval_bytecode_with_module_resolver(bytecode, referrer, resolver)
}

/// Evaluates script bytecode inside a Test262 `$262.agent` whose
/// `AgentCanSuspend()` is `can_block` (see
/// [`vm_import::eval_bytecode_with_module_resolver_in_agent`]).
///
/// # Errors
///
/// Returns runtime failures or malformed bytecode failures.
#[cfg(feature = "agents")]
pub fn eval_bytecode_with_module_resolver_in_agent(
    bytecode: &Bytecode,
    referrer: &str,
    resolver: Box<dyn crate::ModuleResolver>,
    can_block: bool,
) -> Result<Value, RuntimeError> {
    vm_import::eval_bytecode_with_module_resolver_in_agent(bytecode, referrer, resolver, can_block)
}

/// Evaluates a worker agent's script bytecode with `context` installed (see
/// [`vm_import::eval_bytecode_in_agent_context`]).
///
/// # Errors
///
/// Returns runtime failures or malformed bytecode failures.
#[cfg(feature = "agents")]
pub fn eval_bytecode_in_agent_context(
    bytecode: &Bytecode,
    context: crate::agent::AgentContextRef,
) -> Result<Value, RuntimeError> {
    vm_import::eval_bytecode_in_agent_context(bytecode, context)
}

/// Script completion paired with its realm's pending microtask queue.
///
/// Produced by [`eval_bytecode_keep_jobs`] for callers (the Test262 async
/// harness, the CLI) that need to evaluate further code or inspect results
/// before promise reactions run. Call [`EvalOutcome::run_jobs`] to drain the
/// queue when ready; the queue is realm-owned, so it is preserved here rather
/// than living in any global mutable state.
#[derive(Clone, Debug)]
pub struct EvalOutcome {
    /// The script's completion value, before any promise reactions ran.
    pub value: Value,
    env: vm_jobs::JobRoot,
}

impl EvalOutcome {
    /// Drains the realm's pending promise job queue in FIFO order, running
    /// queued microtasks (including ones they enqueue) until the queue is
    /// empty.
    ///
    /// # Errors
    ///
    /// Returns the first runtime failure raised while running a job.
    pub fn run_jobs(&mut self) -> Result<(), RuntimeError> {
        vm_jobs::run_pending_jobs(&mut self.env)
    }
}

/// Evaluates compiled bytecode without draining the promise job queue.
///
/// Returns the script completion value alongside the realm environment that
/// still owns any enqueued microtasks, so the caller controls when reactions
/// run via [`EvalOutcome::run_jobs`].
///
/// # Errors
///
/// Returns runtime failures or malformed bytecode failures.
pub fn eval_bytecode_keep_jobs(bytecode: &Bytecode) -> Result<EvalOutcome, RuntimeError> {
    let (value, env) = vm_jobs::eval_bytecode_keep_jobs(bytecode)?;
    Ok(EvalOutcome { value, env })
}

/// A shared realm for a module graph (see [`vm_module::new_module_host_root`]).
pub(crate) type ModuleRealm = crate::function::Realm;

pub(crate) struct ModuleEvaluation {
    pub(crate) async_result_promise: Option<crate::ObjectRef>,
}

pub(crate) struct ModuleBindings {
    pub(crate) bindings: crate::function::DynamicBindings,
    pub(crate) imports: Vec<ModuleLiveImport>,
}

pub(crate) struct ModuleLiveImport {
    pub(crate) local_name: String,
    pub(crate) bindings: crate::function::DynamicBindings,
    pub(crate) binding_name: String,
}

/// Builds the shared realm and owning host root for a standalone module graph.
/// See [`vm_module::new_module_host_root`].
pub(crate) fn new_module_host_root() -> crate::context::HostRoot {
    vm_module::new_module_host_root()
}

/// Compiles a module body to strict global-scope bytecode.
///
/// # Errors
///
/// Returns a compiler error for syntax outside the bytecode subset.
pub(crate) fn compile_module_with_stack_window(
    script: &Script,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, CompileError> {
    compiler::compile_module_with_stack_window(script, stack_window)
}

pub(crate) fn compile_module_function_hoists(script: &Script) -> Result<Bytecode, RuntimeError> {
    compiler::compile_module_function_hoists(script)
}

/// Compiles and evaluates a prelude *script* against the shared graph realm
/// before any module body runs, so its top-level bindings are visible to every
/// module. See [`vm_module::eval_prelude_script`].
///
/// # Errors
///
/// Returns parser, compiler, or VM runtime failures.
pub(crate) fn eval_prelude_script(
    source: &str,
    realm: &ModuleRealm,
) -> Result<(), crate::RuntimeError> {
    let stack_window = realm.group().stack_policy().active_stack_window();
    let script = qjs_parser::parse_with_options(
        source,
        qjs_parser::ParseOptions {
            mode: qjs_parser::ParseMode::Script,
            stack_window,
        },
    )
    .map_err(|error| {
        if error.is_stack_overflow() {
            realm
                .group()
                .stack_policy()
                .stack_overflow_error_in_realm(realm)
        } else {
            crate::RuntimeError {
                thrown: None,
                message: error.message,
            }
        }
    })?;
    let bytecode =
        compile_script_classified_with_stack_window(&script, stack_window).map_err(|e| e.error)?;
    vm_module::eval_prelude_script(&bytecode, realm)
}

/// Evaluates a module body against the shared graph realm seeded with the
/// module's canonical cells. See [`vm_module::eval_module_body`].
pub(crate) fn eval_module_body(
    bytecode: &std::rc::Rc<Bytecode>,
    realm: &ModuleRealm,
    host: Option<crate::module::ModuleHostRef>,
    module_bindings: ModuleBindings,
    drain: bool,
) -> Result<ModuleEvaluation, RuntimeError> {
    vm_module::eval_module_body(bytecode, realm, host, module_bindings, drain)
}

pub(crate) fn eval_module_function_hoists(
    bytecode: &Bytecode,
    realm: &ModuleRealm,
    host: Option<crate::module::ModuleHostRef>,
    module_bindings: ModuleBindings,
) -> Result<(), RuntimeError> {
    vm_module::eval_module_function_hoists(bytecode, realm, host, module_bindings)
}

/// Establish canonical declaration cells before linking namespaces or imports.
pub(crate) fn initialize_module_cells(
    bytecode: &Bytecode,
    bindings: &crate::function::DynamicBindings,
    imported_names: &[String],
) {
    for meta in bytecode.scope_declarations(crate::binding::ScopeId(0)) {
        if imported_names.contains(&meta.name) {
            continue;
        }
        let value = (meta.initialization == crate::binding::InitPolicy::Undefined)
            .then_some(Value::undefined());
        let name = meta.name.clone();
        bindings.insert_cell(
            name,
            crate::binding::BindingCell::with_metadata(meta, value),
        );
    }
}

pub(crate) fn eval_bytecode_with_env(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
) -> FunctionBytecodeResult {
    let with_stack = Vec::new();
    vm::eval_function_bytecode(bytecode, env, runtime, Vec::new(), with_stack, true, None)
}

pub(crate) fn eval_bytecode_with_env_ephemeral_global_lexicals(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
) -> FunctionBytecodeResult {
    let with_stack = Vec::new();
    vm::eval_function_bytecode(bytecode, env, runtime, Vec::new(), with_stack, false, None)
}
