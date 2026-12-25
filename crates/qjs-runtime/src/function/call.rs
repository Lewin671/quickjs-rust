//! JS call/construct entry owns typed callee state and borrows RuntimeServices.
//! Parameters/rest seed positional slots before capture/mapped cells. Native
//! entries reborrow Context with a call site; they construct no activation.
//! Constructor targets are explicit and never overwrite caller lexical state.
//! Synchronous startup consumes borrowed inputs before a suspension is retained.
//! A slot-backed entry of a closure over a retained chain requires that
//! chain's per-holder-epoch proof (`lexical_scope_admits_entry`).

use std::{collections::HashMap, rc::Rc};

use crate::{
    Bytecode, Function, NativeFunction, ObjectRef, RuntimeError, Value,
    bytecode::{
        DirectCallSlots, DirectCallUpvalues, eval_call_bytecode, eval_function_bytecode,
        eval_shared_stack_direct_leaf, frame_call_plan_if_admitted,
        frame_construct_plan_if_admitted,
    },
    native::call_native_function,
};

use super::call_frame::{CallCompletionPolicy, PreparedBytecodeCall, missing_bytecode_body};
use super::{InstanceElementInitializer, function_call_this};

pub(crate) fn call_function(
    callee: Value,
    this_value: Value,
    argument_values: Vec<Value>,
    env: &mut crate::context::Context<'_>,
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    call_with_arguments(
        &callee,
        this_value,
        &argument_values,
        env,
        is_construct,
        is_construct.then_some(&callee),
    )
}

/// Common host/callback/native entry. Only semantic forwarding lists (bound
/// arguments and Proxy trap arrays) need ownership; ordinary calls borrow.
pub(crate) fn call_with_arguments(
    callee: &Value,
    mut this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    is_construct: bool,
    new_target: Option<&Value>,
) -> Result<Value, RuntimeError> {
    let mut owned_callee: Option<Value> = None;
    let mut owned_args: Option<Vec<Value>> = None;
    let mut active_is_construct = is_construct;
    let mut active_new_target = new_target;
    let mut bound_hops: u32 = 0;
    let mut call_forward_steps: usize = 0;
    let max_forward_steps = env.runtime.stack_policy().max_js_frames();

    loop {
        if bound_hops != 0 && (bound_hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        let current_callee = owned_callee.as_ref().unwrap_or(callee);
        let current_args = owned_args.as_deref().unwrap_or(argument_values);
        if let Some(proxy) = current_callee.as_proxy() {
            if active_is_construct {
                return crate::proxy::proxy_construct(
                    proxy.clone(),
                    current_callee.clone(),
                    current_args.to_vec(),
                    env,
                );
            }
            return crate::proxy::proxy_apply(
                proxy.clone(),
                this_value,
                current_args.to_vec(),
                env,
            );
        }
        let Some(function) = current_callee.as_function() else {
            return Err(RuntimeError {
                thrown: None,
                message: "value is not callable".to_owned(),
            });
        };
        let Some(bound) = &function.bound else {
            break;
        };
        if !active_is_construct
            && matches!(
                (bound.target).view(),
                crate::ValueView::Function(target)
                    if target.native == Some(NativeFunction::FunctionPrototypeCall)
            )
        {
            call_forward_steps += 1;
            if call_forward_steps > max_forward_steps {
                return Err(env
                    .runtime
                    .stack_policy()
                    .stack_overflow_error(env.creation_context_ref()));
            }
            let mut combined_arguments =
                Vec::with_capacity(bound.arguments.len() + current_args.len());
            combined_arguments.extend_from_slice(&bound.arguments);
            combined_arguments.extend_from_slice(current_args);
            let call_this = combined_arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined());
            let next_args = combined_arguments
                .get(usize::from(!combined_arguments.is_empty())..)
                .unwrap_or_default()
                .to_vec();
            let next_callee = bound.this_value.clone();
            owned_callee = Some(next_callee);
            this_value = call_this;
            owned_args = Some(next_args);
            active_is_construct = false;
            active_new_target = None;
            bound_hops = bound_hops.wrapping_add(1);
            continue;
        }
        let mut bound_arguments = Vec::with_capacity(bound.arguments.len() + current_args.len());
        bound_arguments.extend_from_slice(&bound.arguments);
        bound_arguments.extend_from_slice(current_args);
        let next_callee = bound.target.clone();
        if !active_is_construct {
            this_value = bound.this_value.clone();
        }
        owned_callee = Some(next_callee);
        owned_args = Some(bound_arguments);
        bound_hops = bound_hops.wrapping_add(1);
    }
    let callee = owned_callee.as_ref().unwrap_or(callee);
    let argument_values = owned_args.as_deref().unwrap_or(argument_values);
    let is_construct = active_is_construct;
    let new_target = active_new_target;
    let function = callee
        .as_function()
        .expect("call unwrap loop exits on non-bound function");
    if function.is_class_constructor && !is_construct {
        return Err(class_constructor_call_error(function));
    }
    if let Some(entry) = function.native_entry {
        crate::diagnostics::count!(native_calls);
        return call_native_function(
            entry,
            crate::native::CallInfo {
                callee: function,
                this_value: &this_value,
                is_construct,
            },
            argument_values,
            new_target,
            None,
            env,
        );
    }
    if let Some(bytecode) = &function.bytecode {
        // Direct forwarding is attributed at the leaf entry. Keep this proof
        // entirely out of production builds, including its admission probe.
        #[cfg(feature = "perf-counters")]
        if is_construct || !is_direct_leaf_function(callee) {
            crate::diagnostics::count!(ordinary_call_attempts);
        }
        if function.is_generator && function.is_async {
            let enter_function_activation = enter_function_activation(
                function,
                bytecode,
                callee,
                this_value,
                argument_values,
                env,
                new_target,
            );
            return crate::async_generator::call_async_generator_function(
                function,
                enter_function_activation.env,
                enter_function_activation.call_inputs,
                env,
            );
        }
        // Calling a generator function does not run its body, but it does run
        // the parameter prologue synchronously (per FunctionDeclarationInstantiation)
        // and then returns a generator object suspended at the start of the body.
        // A parameter-binding error therefore throws at the call, before the
        // generator object exists.
        if function.is_generator {
            let enter_function_activation = enter_function_activation(
                function,
                bytecode,
                callee,
                this_value,
                argument_values,
                env,
                new_target,
            );
            return crate::generator::make_generator_object(
                function,
                crate::bytecode::prepare_suspended_start(
                    bytecode.clone(),
                    enter_function_activation.env,
                    function.upvalues.clone(),
                    Vec::new(),
                    enter_function_activation.call_inputs,
                    env.runtime,
                ),
                env,
            );
        }
        // Calling an async function does not run its body to completion: it
        // captures the call frame, builds the promise it returns, and drives the
        // body until the first `await` or completion. The returned promise is
        // resolved/rejected with the body's eventual outcome (including
        // parameter-binding errors, which reject rather than throw).
        if function.is_async {
            let enter_function_activation = enter_function_activation(
                function,
                bytecode,
                callee,
                this_value,
                argument_values,
                env,
                new_target,
            );
            return Ok(crate::async_function::call_async_function(
                function,
                enter_function_activation.env,
                enter_function_activation.call_inputs,
                env,
            ));
        }
        // A base-class constructor initializes its instance fields right after
        // the receiver is created, before the constructor body runs. A derived
        // constructor defers this until `super(...)` binds `this`.
        if function.is_class_constructor && !function.is_derived_constructor && is_construct {
            initialize_instance_fields(function, &this_value, env)?;
        }
        // Native callbacks use the same callee-owned direct entry as VM
        // calls. Bodies needing dynamic scope, suspension or a general
        // prologue retain the prepared-frame route below.
        if !is_construct {
            if let Some(plan) = frame_call_plan_if_admitted(function, argument_values.len()) {
                crate::diagnostics::count!(ordinary_call_forwardings);
                crate::diagnostics::count!(direct_leaf_frames);
                return eval_shared_stack_direct_leaf(
                    callee.clone(),
                    this_value,
                    None,
                    argument_values,
                    env.runtime,
                    plan,
                    false,
                );
            }
            if is_direct_leaf_function(callee) {
                crate::diagnostics::count!(ordinary_call_forwardings);
                return call_direct_leaf_function(callee.clone(), this_value, argument_values, env);
            }
        }
        crate::diagnostics::count!(generic_call_frames);
        let prepared = prepare_bytecode_call(
            function,
            bytecode,
            callee,
            this_value,
            argument_values,
            env,
            new_target,
        );
        return run_prepared_bytecode_call(prepared, env.runtime);
    }

    Err(missing_bytecode_body())
}

/// Invokes a callback or host callee without copying its argument slice.
pub(crate) fn call_function_slice(
    callee: &Value,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // Preserve the base callback route: admitted JS bodies never enter the
    // general dispatcher's large generator/async/prepared-frame stack frame.
    if let Some(function) = callee.as_function() {
        if let Some(plan) = frame_call_plan_if_admitted(function, argument_values.len()) {
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            return eval_shared_stack_direct_leaf(
                callee.clone(),
                this_value,
                None,
                argument_values,
                env.runtime,
                plan,
                false,
            );
        }
        if is_direct_leaf_fn(function) {
            return call_direct_leaf_function(callee.clone(), this_value, argument_values, env);
        }
    }
    call_with_arguments(callee, this_value, argument_values, env, false, None)
}

/// Builds everything an ordinary synchronous call needs, without running it.
///
/// Every callable-kind decision -- proxy, bound, native, generator, async,
/// construction -- has been made by the time this runs. One question is left:
/// which environment and slots this body gets.
fn prepare_bytecode_call<'a>(
    function: &'a Function,
    bytecode: &'a Rc<Bytecode>,
    callee: &Value,
    this_value: Value,
    argument_values: &'a [Value],
    env: &mut crate::context::Context<'_>,
    new_target: Option<&Value>,
) -> PreparedBytecodeCall<'a> {
    let is_construct = new_target.is_some();
    let PreparedFunctionActivation {
        env: call_env,
        direct_call_slots,
        call_inputs,
    } = enter_function_activation(
        function,
        bytecode,
        callee,
        this_value,
        argument_values,
        env,
        new_target,
    );
    PreparedBytecodeCall {
        bytecode: Rc::clone(bytecode),
        env: call_env,
        slots: direct_call_slots,
        call_inputs,
        upvalues: function.upvalues.clone(),
        with_stack: Vec::new(),
        completion: CallCompletionPolicy::new(function.is_derived_constructor && is_construct),
    }
}

/// Runs a prepared call and settles what its caller is owed.
fn run_prepared_bytecode_call(
    prepared: PreparedBytecodeCall<'_>,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<Value, RuntimeError> {
    let slot_seeded = prepared.is_slot_seeded();
    let PreparedBytecodeCall {
        bytecode,
        env,
        slots,
        call_inputs,
        upvalues,
        with_stack,
        completion,
    } = prepared;
    if slot_seeded {
        let slots = slots.expect("a slot-seeded call carries its slots");
        return eval_call_bytecode(
            &bytecode,
            env,
            runtime,
            Vec::new(),
            Vec::new(),
            Some(slots),
            None,
        );
    }
    if !completion.finishes_derived_construct() {
        return eval_call_bytecode(
            &bytecode,
            env,
            runtime,
            upvalues,
            with_stack,
            None,
            call_inputs,
        );
    }
    let result = eval_function_bytecode(
        &bytecode,
        env,
        runtime,
        upvalues,
        with_stack,
        true,
        call_inputs,
    );
    if completion.finishes_derived_construct() {
        return finish_derived_construct(result);
    }
    result.value
}

/// Runs an admitted ordinary callee directly on the active shared `FrameStorage`
/// (or a pooled depth-0 storage at host entry) without constructing an
/// `ActivationContext`, `DirectCallSlots`, or `ColdFrame`.
#[inline(never)]
pub(crate) fn call_direct_leaf_function(
    callee: Value,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    crate::diagnostics::count!(ordinary_call_attempts);
    let Some(function) = (callee).as_function() else {
        unreachable!("direct leaf predicate only accepts functions");
    };
    crate::diagnostics::count!(direct_leaf_frames);
    if let Some(plan) = frame_call_plan_if_admitted(function, argument_values.len()) {
        return eval_shared_stack_direct_leaf(
            callee,
            this_value,
            None,
            argument_values,
            env.runtime,
            plan,
            false,
        );
    }
    call_direct_leaf_slow(function, this_value, argument_values, env)
}

#[cold]
#[inline(never)]
fn call_direct_leaf_slow(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let bytecode = function.bytecode.as_ref().expect("guarded compiled call");
    let PreparedFunctionActivation {
        env: call_env,
        direct_call_slots,
        ..
    } = enter_indexed_function_activation(
        function,
        bytecode,
        this_value,
        argument_values,
        env,
        None,
    );
    eval_call_bytecode(
        bytecode,
        call_env,
        env.runtime,
        Vec::new(),
        Vec::new(),
        direct_call_slots,
        None,
    )
}

/// Constructs an ordinary bytecode function through the same direct-leaf
/// shared-stack entry an ordinary call uses, instead of the general
/// `construct_function` path that initializes the complete semantic frame.
pub(crate) fn try_construct_direct_leaf_function(
    callee: &Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let function = callee.as_function()?;
    if function.native.is_some() || function.bound.is_some() || !function.constructable {
        return None;
    }
    let construct_plan = frame_construct_plan_if_admitted(function, argument_values.len());
    let class_fields = if function.is_class_constructor {
        if construct_plan.is_none()
            && (!is_direct_construct_class(function) || !lexical_scope_admits_entry(function))
        {
            return None;
        }
        Some(function.instance_elements())
    } else {
        if construct_plan.is_none() && !is_direct_leaf_function(callee) {
            return None;
        }
        None
    };
    let receiver = function.direct_instance_receiver(env.realm().atoms())?;
    let bytecode = function
        .bytecode
        .as_ref()
        .expect("direct leaf predicate requires bytecode");
    crate::diagnostics::count!(ordinary_call_attempts);
    crate::diagnostics::count!(direct_leaf_frames);
    // A base class initializes its instance fields before the body runs.
    if let Some(elements) = class_fields
        && let Err(error) = initialize_direct_instance_fields(&elements, &receiver, env)
    {
        return Some(Err(error));
    }
    let result = if let Some(plan) = construct_plan {
        eval_shared_stack_direct_leaf(
            callee.clone(),
            Value::object(receiver.clone()),
            Some(callee.clone()),
            argument_values,
            env.runtime,
            plan,
            true,
        )
    } else {
        let PreparedFunctionActivation {
            env: call_env,
            direct_call_slots,
            ..
        } = enter_indexed_function_activation(
            function,
            bytecode,
            Value::object(receiver.clone()),
            argument_values,
            env,
            Some(callee.clone()),
        );
        eval_call_bytecode(
            bytecode,
            call_env,
            env.runtime,
            Vec::new(),
            Vec::new(),
            direct_call_slots,
            None,
        )
    };
    Some(match result.map(crate::Value::into_owned) {
        Ok(crate::ValueOwned::Object(ref object)) if crate::symbol::is_symbol_primitive(object) => {
            Ok(Value::object(receiver))
        }
        Ok(
            value @ (crate::ValueOwned::Array(_)
            | crate::ValueOwned::Function(_)
            | crate::ValueOwned::Map(_)
            | crate::ValueOwned::Set(_)
            | crate::ValueOwned::Object(_)
            | crate::ValueOwned::Proxy(_)),
        ) => {
            let value = value.into_value();
            Ok(value)
        }
        Ok(_) => Ok(Value::object(receiver)),
        Err(error) => Err(error),
    })
}

/// Whether every instance element of a base class is a public string-keyed
/// field with a constant or direct-leaf initializer (independent of body
/// `can_seed_base_class_constructor_slots`, so `FrameTemplate` constructors
/// with inline cells or lazy `arguments` can also reuse this check).
pub(crate) fn class_has_only_direct_public_fields(function: &Function) -> bool {
    function
        .instance_elements()
        .iter()
        .all(|element| match element {
            InstanceElementInitializer::PublicField(field) => {
                field.shared_string_key().is_some()
                    && field.initializer.as_ref().is_none_or(|thunk| {
                        thunk
                            .bytecode
                            .as_ref()
                            .is_some_and(|bytecode| bytecode.constant_return().is_some())
                            || is_direct_leaf_function(&Value::function(thunk.clone()))
                    })
            }
            InstanceElementInitializer::PrivateElement(_) => false,
        })
}

/// Whether every instance element of a base class is a public string-keyed
/// field with a proven primitive constant initializer, allowing side-effect-free
/// installation inside Phase-1 `RegOp::New`.
pub(crate) fn has_only_constant_public_fields(function: &Function) -> bool {
    function
        .instance_elements()
        .iter()
        .all(|element| constant_public_field(element).is_some())
}

#[inline(never)]
fn install_constant_fields_slice(
    receiver: &ObjectRef,
    elements: &[InstanceElementInitializer],
) -> bool {
    let fields = elements
        .iter()
        .map(|element| constant_public_field(element).expect("verified constant field"));
    receiver.install_constant_class_fields(fields)
}

/// Installs all constant-only public fields of a base class onto a freshly
/// allocated `receiver` in Phase 1 without running any JS code. Returns
/// `false` if any field cannot be installed via the fast ordinary-object path
/// (e.g., duplicate keys or non-ordinary shape), allowing the caller to fall
/// back to Phase 2 before mutating caller registers.
#[inline(never)]
pub(crate) fn try_install_constant_public_fields(
    function: &Function,
    receiver: &ObjectRef,
) -> bool {
    let elements = function.instance_elements();
    match elements.len() {
        0 => true,
        1 => {
            let Some((key, value, plan)) = constant_public_field(&elements[0]) else {
                return false;
            };
            receiver.install_shared_class_field(key, value, plan)
        }
        _ => {
            if !elements
                .iter()
                .all(|element| constant_public_field(element).is_some())
            {
                return false;
            }
            install_constant_fields_slice(receiver, &elements)
        }
    }
}

/// Whether `new` on a class constructor may take the direct-leaf construct
/// path: a base class whose body the slot-seeding predicate admits and whose
/// instance elements are all public string-keyed fields with initializers
/// the direct-leaf call can run. Memoized on first construction, which is
/// after class definition recorded every element.
pub(crate) fn is_direct_construct_class(function: &Function) -> bool {
    if let Some(eligible) = function.direct_construct_eligible.get() {
        return eligible;
    }
    let eligible = !function.is_derived_constructor
        && function
            .bytecode
            .as_ref()
            .is_some_and(|bytecode| can_seed_base_class_constructor_slots(function, bytecode))
        && class_has_only_direct_public_fields(function);
    function.direct_construct_eligible.set(Some(eligible));
    eligible
}

/// Installs a base class's public string-keyed instance fields on a freshly
/// built receiver, in definition order, exactly as `initialize_instance_fields`
/// does: a literal initializer is read directly, any other runs as a
/// direct-leaf call with `this` = the receiver, and the value is defined as
/// an ordinary enumerable, writable, configurable data property. The receiver
/// is fresh, so it is never the realm's global object; a previous
/// initializer may still have made it non-extensible or defined the key, in
/// which case the general define path (and its TypeError) is used.
pub(crate) fn initialize_direct_instance_fields(
    elements: &[InstanceElementInitializer],
    receiver: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let mut next = 0;
    let mut segments = ConstantFieldSegments::default();
    while next < elements.len() {
        let installed = segments.install(elements, next, receiver);
        if installed != 0 {
            next += installed;
            continue;
        }
        let element = &elements[next];
        next += 1;
        let InstanceElementInitializer::PublicField(field) = element else {
            unreachable!("direct construct admission accepts public fields only");
        };
        let value = match &field.initializer {
            None => Value::undefined(),
            Some(thunk) => {
                let bytecode = thunk
                    .bytecode
                    .as_ref()
                    .expect("direct construct admission requires thunk bytecode");
                match bytecode.constant_return() {
                    Some(value) => value.clone(),
                    None => call_direct_leaf_function(
                        Value::function(thunk.clone()),
                        Value::object(receiver.clone()),
                        &[],
                        env,
                    )?,
                }
            }
        };
        let key = field
            .shared_string_key()
            .expect("direct construct admission requires string keys");
        if !receiver.install_shared_class_field(key, &value, &field.definition_plan) {
            let define_env = &mut *env;
            crate::bytecode::install_field_value(
                &Value::object(receiver.clone()),
                field.property_key(),
                value,
                define_env,
            )?;
        }
    }
    Ok(())
}

#[inline]
pub(crate) fn is_direct_leaf_fn(function: &Function) -> bool {
    let shape_ok = if let Some(eligible) = function.direct_leaf_call_eligible.get() {
        eligible
    } else {
        let eligible = function
            .bytecode
            .as_ref()
            .is_some_and(|bytecode| can_seed_direct_leaf_call(function, bytecode));
        function.direct_leaf_call_eligible.set(Some(eligible));
        eligible
    };
    shape_ok && lexical_scope_admits_entry(function)
}

pub(crate) fn is_direct_leaf_function(callee: &Value) -> bool {
    matches!(callee.view(), crate::ValueView::Function(function) if is_direct_leaf_fn(function))
}

/// Whether an indexed entry of `function` may run without its retained
/// lexical scope: always for a function without one; otherwise only while
/// every free name of its body resolves globally through that chain
/// (`ScopeCursor::resolves_globally`), decided once per holder epoch.
#[inline(always)]
pub(crate) fn lexical_scope_admits_entry(function: &Function) -> bool {
    let state = function.lexical_scope_proof.get();
    state == 0 || lexical_scope_proof_holds(function, state)
}

/// The retained-scope half of `lexical_scope_admits_entry`, kept out of line
/// so that the common no-scope check stays one load in every call path.
#[inline(never)]
fn lexical_scope_proof_holds(function: &Function, state: u64) -> bool {
    let realm = function.creation_realm();
    let epoch = realm.atoms().holder_epoch();
    if state >> 1 == epoch + 1 {
        return state & 1 != 0;
    }
    prove_lexical_scope(function, realm.atoms(), epoch)
}

#[cold]
#[inline(never)]
fn prove_lexical_scope(
    function: &Function,
    domain: &crate::property::atom::AtomDomain,
    epoch: u64,
) -> bool {
    let proven = match (function.lexical_scope(), function.bytecode.as_ref()) {
        (Some(cursor), Some(bytecode)) => {
            // Live chain resolution precedes the received-cell fallback, so
            // captured names must also resolve to exactly the received cells.
            let slots = bytecode.received_upvalue_slots();
            let mut captured = Vec::with_capacity(slots.len());
            let mut named = true;
            for (&slot, cell) in slots.iter().zip(&function.upvalues) {
                match bytecode.binding_meta(slot) {
                    Some(meta) => captured.push((meta.name.clone(), cell)),
                    None => named = false,
                }
            }
            sort_captured_bindings(&mut captured);
            let captured: Vec<_> = captured
                .iter()
                .map(|(name, cell)| (name.as_str(), *cell))
                .collect();
            named
                && slots.len() == function.upvalues.len()
                && cursor.resolves_globally(bytecode.global_names(), &captured, domain)
        }
        _ => false,
    };
    if !proven {
        crate::diagnostics::count!(lexical_scope_entry_rejections);
    }
    function
        .lexical_scope_proof
        .set(((epoch + 1) << 1) | u64::from(proven));
    proven
}

pub(crate) fn class_constructor_call_error(function: &Function) -> RuntimeError {
    let detail = "class constructor cannot be invoked without 'new'";
    let message = format!("TypeError: {detail}");
    let thrown = function
        .realm()
        .and_then(|realm| realm.error_prototype(crate::context::ErrorKind::TypeError))
        .map(|prototype| Box::new(crate::error::error_value_with_prototype(prototype, detail)));
    RuntimeError { thrown, message }
}

/// Runs a class constructor's instance-field initializers, in definition
/// order, installing each field on the receiver via CreateDataPropertyOrThrow.
/// Each initializer thunk evaluates with `this` = the receiver; a field with no
/// initializer installs `undefined`.
pub(crate) fn initialize_instance_fields(
    function: &Function,
    this_value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let elements = function.instance_elements();
    let mut next = 0;
    let mut segments = ConstantFieldSegments::default();
    while next < elements.len() {
        if let Some(object) = this_value.as_object() {
            let installed = segments.install(&elements, next, object);
            if installed != 0 {
                for element in &elements[next..next + installed] {
                    let (key, _, _) =
                        constant_public_field(element).expect("installed constant field");
                    env.sync_realm_global_object_js_property(object, key);
                }
                next += installed;
                continue;
            }
        }
        let element = &elements[next];
        next += 1;
        match element {
            InstanceElementInitializer::PublicField(field) => {
                let value = match &field.initializer {
                    Some(thunk) => call_field_initializer(thunk, this_value.clone(), env)?,
                    None => Value::undefined(),
                };
                if let Some(key) = field.shared_string_key()
                    && let Some(object) = this_value.as_object()
                    && is_ordinary_public_field_receiver(object)
                    && object.install_shared_class_field(key, &value, &field.definition_plan)
                {
                    env.sync_realm_global_object_js_property(object, key);
                } else {
                    crate::bytecode::install_field_value(
                        this_value,
                        field.property_key(),
                        value,
                        env,
                    )?;
                }
            }
            InstanceElementInitializer::PrivateElement(private) => {
                crate::bytecode::apply_instance_private_element(
                    function, this_value, private, env,
                )?;
            }
        }
    }
    Ok(())
}

/// Returns only a resolved public string key and a proven primitive constant.
/// The existing bytecode proof excludes code execution and per-instance identity.
type ConstantPublicField<'a> = (
    &'a crate::JsString,
    &'a Value,
    &'a std::cell::RefCell<crate::value::layout::FieldPlans>,
);
fn constant_public_field(element: &InstanceElementInitializer) -> Option<ConstantPublicField<'_>> {
    let InstanceElementInitializer::PublicField(field) = element else {
        return None;
    };
    let value = match &field.initializer {
        None => const { &Value::undefined() },
        Some(thunk) => thunk.bytecode.as_ref()?.constant_return()?,
    };
    if !matches!(
        value.view(),
        crate::ValueView::Undefined
            | crate::ValueView::Null
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Number(_)
            | crate::ValueView::String(_)
            | crate::ValueView::BigInt(_)
    ) {
        return None;
    }
    Some((field.shared_string_key()?, value, &field.definition_plan))
}

/// Scans each observer-free segment once, including segments that decline.
/// Sequential definitions cannot make a declined segment worth re-probing:
/// they execute no code. Retry only at its boundary, after which an initializer
/// or private/symbol element may change the receiver's state.
#[derive(Default)]
struct ConstantFieldSegments {
    retry_at: usize,
    #[cfg(test)]
    inspected: usize,
}

impl ConstantFieldSegments {
    fn install(
        &mut self,
        elements: &[InstanceElementInitializer],
        next: usize,
        receiver: &ObjectRef,
    ) -> usize {
        if next < self.retry_at {
            return 0;
        }
        let count = elements[next..]
            .iter()
            .take_while(|element| {
                #[cfg(test)]
                {
                    self.inspected += 1;
                }
                constant_public_field(element).is_some()
            })
            .count();
        self.retry_at = next + count.max(1);
        if count < 2 {
            return 0;
        }
        if install_constant_fields_slice(receiver, &elements[next..next + count]) {
            count
        } else {
            0
        }
    }
}

fn sort_captured_bindings(slice: &mut [(String, &crate::binding::BindingCell)]) {
    fn sift_down(
        slice: &mut [(String, &crate::binding::BindingCell)],
        mut root: usize,
        end: usize,
    ) {
        loop {
            let mut child = root * 2 + 1;
            if child >= end {
                break;
            }
            if child + 1 < end && slice[child].0 < slice[child + 1].0 {
                child += 1;
            }
            if slice[root].0 >= slice[child].0 {
                break;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = slice.len();
    if len <= 1 {
        return;
    }
    for start in (0..len / 2).rev() {
        sift_down(slice, start, len);
    }
    for end in (1..len).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

/// Whether a string-keyed class field can reuse the existing ordinary-object
/// shared-key write. The generic DefineProperty route remains authoritative for
/// every receiver with custom string-key behavior.
fn is_ordinary_public_field_receiver(object: &ObjectRef) -> bool {
    !crate::typed_array::is_typed_array_object(object)
        && !object.is_module_namespace_exotic()
        && !object.is_array_prototype_exotic()
        && !object.is_symbol_object()
}

/// Evaluates a class field initializer with the receiver supplied by class
/// construction. Simple initializers have no observable compatibility
/// environment: their receiver and captures are already represented by VM
/// slots, and direct eval/closure/super cases are excluded by the leaf guard.
/// Run those thunks through the same allocation-light path as ordinary leaf
/// calls; semantic-heavy initializers retain the complete call machinery.
pub(crate) fn call_field_initializer(
    thunk: &Function,
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // `x = 0` compiles to `return 0`; the constant is the whole effect.
    if let Some(value) = thunk
        .bytecode
        .as_ref()
        .and_then(|bytecode| bytecode.constant_return())
    {
        return Ok(value.clone());
    }
    let callee = Value::function(thunk.clone());
    if is_direct_leaf_function(&callee) {
        return call_direct_leaf_function(callee, this_value, &[], env);
    }
    call_function(callee, this_value, Vec::new(), env, false)
}

fn finish_derived_construct(
    result: crate::bytecode::FunctionBytecodeResult,
) -> Result<Value, RuntimeError> {
    let bound_this = result.bound_this;
    let value = result.value?;
    match value.view() {
        // A Symbol (or BigInt) primitive is represented as an object reference
        // but is not an Object, so it does not override `this`; it is a TypeError
        // like any other primitive return.
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => {
            Err(primitive_derived_return_error())
        }
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Object(_)
        | crate::ValueView::Proxy(_) => Ok(value),
        crate::ValueView::Undefined => match bound_this {
            Some(this_value) => Ok(this_value),
            None => Err(RuntimeError {
                thrown: None,
                message: "ReferenceError: must call super constructor before returning \
                          from derived constructor"
                    .to_owned(),
            }),
        },
        // A primitive explicit return from a derived constructor is a
        // TypeError per the spec.
        _ => Err(primitive_derived_return_error()),
    }
}

fn primitive_derived_return_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: derived constructor may only return an object or undefined".to_owned(),
    }
}

pub(crate) fn construct_function(
    target: Value,
    new_target: Value,
    argument_values: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    construct_function_slice(target, new_target, &argument_values, env)
}

pub(crate) fn construct_function_slice(
    mut target: Value,
    mut new_target: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut owned_args: Option<Vec<Value>> = None;
    let mut bound_hops: u32 = 0;
    loop {
        if bound_hops != 0 && (bound_hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        // A constructor Proxy dispatches through its `construct` trap. The trap (or
        // a forwarded target construction) produces the instance directly, so the
        // ordinary receiver-allocation path below is skipped.
        if let Some(proxy) = target.as_proxy() {
            ensure_constructor(&new_target)?;
            let args = owned_args.as_deref().unwrap_or(argument_values);
            return crate::proxy::proxy_construct(proxy.clone(), new_target, args.to_vec(), env);
        }
        // A bound function's [[Construct]] prepends the bound arguments and forwards
        // to its target. Per step 4, when the bound function is itself the
        // `new.target` (`new B()` where `B = A.bind()`), `new.target` becomes the
        // target so the constructed instance and `new.target` observe the target,
        // not the bound wrapper. Reflect.construct with an explicit new.target keeps
        // it. Unwrapping here (before the receiver is allocated from
        // `new.target.prototype`) also handles chained binds.
        let Some(function) = target.as_function() else {
            break;
        };
        let Some(bound) = &function.bound else {
            break;
        };
        let real_target = bound.target.clone();
        let current_args = owned_args.as_deref().unwrap_or(argument_values);
        let mut combined_arguments = Vec::with_capacity(bound.arguments.len() + current_args.len());
        combined_arguments.extend_from_slice(&bound.arguments);
        combined_arguments.extend_from_slice(current_args);
        if target.same_value(&new_target) {
            new_target = real_target.clone();
        }
        target = real_target;
        owned_args = Some(combined_arguments);
        bound_hops = bound_hops.wrapping_add(1);
    }
    let argument_values = owned_args.as_deref().unwrap_or(argument_values);
    if let Some(function) = (target).as_function()
        && function.native.is_some()
        && target.same_value(&new_target)
        && let Some(result) = super::construct_intrinsic_directly(function, argument_values, env)
    {
        return result;
    }
    if target.same_value(&new_target)
        && let Some(result) = try_construct_direct_leaf_function(&target, argument_values, env)
    {
        return result;
    }
    ensure_constructor(&target)?;
    ensure_constructor(&new_target)?;

    // Make `new.target` visible to the constructor frame (and, via `super(...)`,
    // to ancestor constructors) so subclass instances get the right prototype.

    // A derived constructor must create its `this` through `super(...)`, so it
    // receives no pre-built receiver. Some native constructors also need to run
    // argument validation before the user-observable `new.target.prototype`
    // access that allocates the receiver.
    let is_derived = matches!((target).view(), crate::ValueView::Function(function) if function.is_derived_constructor);
    let constructs_receiver_lazily = native_constructs_receiver_lazily(&target);

    (|| {
        let this_value = if is_derived || constructs_receiver_lazily {
            Value::undefined()
        } else {
            let prototype = construct_prototype_slot(&target, &new_target, env)?;
            Value::object(match (new_target).view() {
                crate::ValueView::Function(function) => {
                    function.new_instance_receiver(prototype, env.realm().atoms())
                }
                _ => ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms()),
            })
        };

        let result =
            match construct_on_clean_frame(&target, &new_target, &this_value, argument_values, env)
            {
                Some(result) => result?,
                None => call_with_arguments(
                    &target,
                    this_value.clone(),
                    argument_values,
                    env,
                    true,
                    Some(&new_target),
                )?,
            };

        match result.view() {
            crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => {
                if is_derived || constructs_receiver_lazily {
                    Ok(result)
                } else {
                    Ok(this_value)
                }
            }
            crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Object(_)
            | crate::ValueView::Proxy(_) => Ok(result),
            // A derived constructor that returns no object must have called
            // `super(...)`, which bound `this` and is returned as the result.
            _ if is_derived || constructs_receiver_lazily => Ok(result),
            _ => Ok(this_value),
        }
    })()
}

/// Runs a base constructor whose receiver already exists on a clean frame:
/// the parent of a `super(...)` call, and `Reflect.construct` with another
/// `new.target`. The frame carries `new_target`, so a body that reads it, or
/// that needs a binding owner later, sees the same value as the general route.
/// `None` when the body needs a prepared frame; nothing has run then.
fn construct_on_clean_frame(
    target: &Value,
    new_target: &Value,
    this_value: &Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let function = target.as_function()?;
    let plan = frame_construct_plan_if_admitted(function, argument_values.len())?;
    crate::diagnostics::count!(ordinary_call_attempts);
    crate::diagnostics::count!(direct_leaf_frames);
    if function.is_class_constructor
        && let Err(error) = initialize_instance_fields(function, this_value, env)
    {
        return Some(Err(error));
    }
    Some(eval_shared_stack_direct_leaf(
        target.clone(),
        this_value.clone(),
        Some(new_target.clone()),
        argument_values,
        env.runtime,
        plan,
        true,
    ))
}

fn native_constructs_receiver_lazily(target: &Value) -> bool {
    matches!(target.view(), crate::ValueView::Function(function) if function.native.is_some())
}

pub(crate) fn construct_prototype_slot(
    _target: &Value,
    new_target: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    crate::property::get_prototype_from_constructor(new_target, None, None, env)
}

pub(crate) fn ensure_constructor(value: &Value) -> Result<(), RuntimeError> {
    match value.view() {
        crate::ValueView::Function(function) if function.constructable => Ok(()),
        crate::ValueView::Proxy(proxy) if crate::proxy::proxy_is_constructor(proxy) => Ok(()),
        _ => Err(not_constructor_error()),
    }
}

fn not_constructor_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: value is not a constructor".to_owned(),
    }
}

pub(crate) struct PreparedFunctionActivation<'a> {
    pub(crate) env: crate::context::ActivationContext,
    pub(crate) direct_call_slots: Option<DirectCallSlots<'a>>,
    pub(crate) call_inputs: Option<crate::function::CallInputs<'a>>,
}

pub(crate) fn enter_indexed_function_activation<'a>(
    function: &'a Function,
    bytecode: &'a Bytecode,
    this_value: Value,
    argument_values: &'a [Value],
    env: &mut crate::context::Context<'_>,
    new_target: Option<Value>,
) -> PreparedFunctionActivation<'a> {
    // Ordinary leaf calls and direct base class constructions both reach
    // this frame; the class-constructor TypeError is the caller's concern.
    debug_assert!(can_seed_slot_backed_call(function, bytecode));
    let mut frame_env = enter_indexed_activation(function);
    let receiver = if bytecode.uses_lexical_this() {
        function_call_this(
            Some(this_value),
            &crate::context::Context {
                runtime: env.runtime,
                activation: (&mut frame_env).into(),
                native: None,
            },
            function.is_strict,
        )
    } else {
        Value::undefined()
    };
    bind_indexed_call_owner(function, &mut frame_env, receiver, new_target);
    PreparedFunctionActivation {
        env: frame_env,
        call_inputs: None,
        direct_call_slots: Some(DirectCallSlots {
            parameter_slots: bytecode.parameter_slots(),
            arguments: argument_values,
            upvalues: DirectCallUpvalues::Function(function),
            realm_upvalue_slots: function.realm_upvalue_slots,
        }),
    }
}

pub(crate) fn enter_function_activation<'a>(
    function: &'a Function,
    bytecode: &'a Bytecode,
    callee: &Value,
    this_value: Value,
    argument_values: &'a [Value],
    env: &mut crate::context::Context<'_>,
    new_target: Option<&Value>,
) -> PreparedFunctionActivation<'a> {
    let is_construct = new_target.is_some();
    let use_direct_call_slots = (is_direct_leaf_function(callee)
        || (is_construct && can_seed_base_class_constructor_slots(function, bytecode)))
        && function.lexical_scope().is_none();
    let mut frame_env = crate::context::ActivationContext::new(
        selected_function_creation(function),
        crate::context::ExecutionMode::Function,
    );
    frame_env.strict = function.is_strict;
    frame_env.set_scope_cursor(function.lexical_scope());
    if let Some(owner) = function.lexical_call() {
        frame_env.inherit_call_owner(owner);
    } else {
        let needs_receiver = bytecode.needs_call_receiver() || is_construct;
        let receiver = if needs_receiver {
            function_call_this(
                Some(this_value),
                &crate::context::Context {
                    runtime: env.runtime,
                    activation: (&mut frame_env).into(),
                    native: None,
                },
                function.is_strict,
            )
        } else {
            Value::undefined()
        };
        let derived = function.is_derived_constructor && is_construct;
        let this = if derived {
            crate::context::ThisBinding::Derived(super::BindingCell::with_metadata(
                crate::binding::BindingMetaRef::dynamic("this".into(), true, false),
                None,
            ))
        } else {
            crate::context::ThisBinding::Initialized(receiver)
        };
        let mut owner = crate::context::CallOwner {
            this,
            class: None,
            kind: function.owner_kind,
        };
        if is_construct {
            owner.set_new_target(new_target.cloned());
        }
        owner.set_class_state(
            function.home_object(),
            function.super_constructor(),
            derived.then(|| callee.clone()),
        );
        frame_env.set_call_owner(owner);
    }
    let direct_call_slots = use_direct_call_slots.then(|| DirectCallSlots {
        parameter_slots: bytecode.parameter_slots(),
        arguments: argument_values,
        upvalues: DirectCallUpvalues::Function(function),
        realm_upvalue_slots: function.realm_upvalue_slots,
    });
    PreparedFunctionActivation {
        env: frame_env,
        direct_call_slots,
        call_inputs: (!use_direct_call_slots).then_some(super::CallInputs {
            function,
            arguments: argument_values,
        }),
    }
}

fn can_seed_direct_leaf_call(function: &Function, bytecode: &Bytecode) -> bool {
    // This predicate feeds the ordinary direct-call dispatcher, which must
    // retain the TypeError for `ClassConstructor()`. Base class constructors
    // can separately reuse these slots only after `enter_function_activation` has proved
    // this is a construction call.
    !function.is_class_constructor && can_seed_slot_backed_call(function, bytecode)
}

fn can_seed_base_class_constructor_slots(function: &Function, bytecode: &Bytecode) -> bool {
    function.is_class_constructor
        && !function.is_derived_constructor
        && can_seed_slot_backed_call(function, bytecode)
}

fn can_seed_slot_backed_call(function: &Function, bytecode: &Bytecode) -> bool {
    // Ordinary constructors use the same slot-backed parameter and receiver
    // model as ordinary calls. Constructor-only state such as `new.target`
    // remains in the small compatibility frame installed by enter_function_activation.
    // An arrow inherits `this`, `arguments`, and `new.target` from the function
    // that created it, none of which a fresh frame provides. One that reads none
    // of them is indistinguishable from an ordinary function here, and arrow
    // callbacks that only use their parameters are the common case.
    (!function.lexical_this || (!bytecode.uses_lexical_this() && !bytecode.reads_new_target()))
        && (!function.lexical_arguments || !bytecode.reads_arguments())
        && !function.is_generator
        && !function.is_async
        && !function.has_name_binding
        && !bytecode.has_rest_parameter()
        && !bytecode.needs_arguments_object()
        && !bytecode.has_dynamic_scope_tree()
        && !bytecode.contains_direct_eval()
        && !bytecode.contains_with()
        && !bytecode.contains_super_operation()
        && !bytecode.creates_capturing_closures()
        // A retained lexical scope is dropped for a slot-backed entry only
        // when no part of the body can observe the chain itself: no eval or
        // with in its tree (above) and no closure that would inherit the
        // chain. Its free names are proven per entry
        // (`lexical_scope_admits_entry`).
        && (!bytecode.creates_closures() || function.lexical_scope().is_none())
}

/// A function owns its immutable creation metadata.
fn selected_function_creation(function: &Function) -> Rc<crate::context::CreationContext> {
    function.creation_context().clone()
}

#[cfg(test)]
mod tests {
    use super::{
        ConstantFieldSegments, can_seed_base_class_constructor_slots, can_seed_direct_leaf_call,
        constant_public_field,
    };
    use crate::{ObjectRef, Property, Value, eval};

    #[test]
    fn declined_long_constant_segment_is_scanned_once() {
        let domain = crate::property::atom::AtomDomain::new();
        let count = 512;
        let fields = (0..count).map(|i| format!("p{i}={i};")).collect::<String>();
        let crate::ValueOwned::Function(class) =
            (eval(&format!("(class {{ {fields} }})")).unwrap()).into_owned()
        else {
            panic!("expected class constructor");
        };
        let elements = class.instance_elements();
        let receiver = ObjectRef::new(std::collections::HashMap::new(), &domain);
        // An unrelated non-configurable descriptor declines before the batch
        // consumes any field. All sequential field definitions still succeed.
        receiver.define_property(
            "fixed".into(),
            Property::data(Value::null(), false, false, false),
        );
        let mut segments = ConstantFieldSegments::default();
        for next in 0..elements.len() {
            assert_eq!(segments.install(&elements, next, &receiver), 0);
            let (key, value, _) = constant_public_field(&elements[next]).unwrap();
            receiver.define_js_property(key, Property::enumerable(value.clone()));
        }
        assert_eq!(segments.inspected, count);
        assert_eq!(receiver.get("p511"), Some(Value::number(511.0)));
    }

    #[test]
    fn base_class_constructor_slot_eligibility_is_construct_only() {
        let crate::ValueOwned::Function(function) = (eval(
            "(class { #value; constructor(value = 1) { this.#value = value; this.target = new.target; } })",
        )
        .expect("class expression should evaluate")).into_owned()
        else {
            panic!("expected class constructor function");
        };
        let bytecode = function
            .bytecode
            .as_ref()
            .expect("class constructor should have bytecode");

        assert!(can_seed_base_class_constructor_slots(&function, bytecode));
        assert!(!can_seed_direct_leaf_call(&function, bytecode));
    }

    #[test]
    fn derived_class_constructor_stays_out_of_slot_seeded_construction() {
        let crate::ValueOwned::Function(function) = (eval(
            "(class extends class {} { constructor(value) { super(); this.value = value; } })",
        )
        .expect("derived class expression should evaluate"))
        .into_owned() else {
            panic!("expected derived class constructor function");
        };
        let bytecode = function
            .bytecode
            .as_ref()
            .expect("derived class constructor should have bytecode");

        assert!(!can_seed_base_class_constructor_slots(&function, bytecode));
        assert!(!can_seed_direct_leaf_call(&function, bytecode));
    }
}

#[cfg(test)]
#[path = "call_activation_tests.rs"]
mod activation_tests;

#[cfg(test)]
#[path = "call_context_tests.rs"]
mod context_tests;

pub(crate) fn enter_indexed_activation(function: &Function) -> crate::context::ActivationContext {
    enter_indexed_activation_with_creation(function, selected_function_creation(function))
}

/// A creation selected at entry is not reselected when lazy state is demanded.
pub(crate) fn enter_indexed_activation_with_creation(
    function: &Function,
    creation: Rc<crate::context::CreationContext>,
) -> crate::context::ActivationContext {
    let call = match function.call_owner_inputs() {
        super::value::CallOwnerInputs::Lexical(owner) => {
            crate::context::LexicalCallContext::Shared(owner)
        }
        super::value::CallOwnerInputs::Root {
            home,
            super_constructor,
        } => {
            let mut owner =
                crate::context::CallOwner::root(Value::undefined(), function.owner_kind);
            owner.set_class_state(home, super_constructor, None);
            crate::context::LexicalCallContext::Inline(owner)
        }
    };
    crate::context::ActivationContext::for_call(creation, call, function.is_strict)
}

/// Finalize an admitted indexed entry before executing its body. VM exits and
/// effectful operations read this owner; positional inputs carry no receiver.
#[inline]
pub(crate) fn bind_indexed_call_owner(
    function: &Function,
    activation: &mut crate::context::ActivationContext,
    receiver: Value,
    new_target: Option<Value>,
) {
    debug_assert!(!function.is_derived_constructor);
    match &mut activation.call {
        crate::context::LexicalCallContext::Inline(owner) => {
            owner.this = crate::context::ThisBinding::Initialized(receiver);
            owner.set_new_target(new_target);
        }
        crate::context::LexicalCallContext::Shared(_) => {
            debug_assert!(function.lexical_this && new_target.is_none());
        }
        crate::context::LexicalCallContext::None => {
            unreachable!("indexed entry requires its canonical call owner")
        }
    }
}
