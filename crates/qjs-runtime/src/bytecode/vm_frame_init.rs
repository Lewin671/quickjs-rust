//! Frame construction: turning a compiled body plus a caller environment into
//! a runnable [`FrameState`].
//!
//! Building an activation and running one are distinct responsibilities;
//! root scripts construct a [`Vm`], while stacked synchronous JS calls build a
//! [`FrameState`] directly via [`build_frame_state`] and push it onto the active
//! VM's explicit heap activation stack without constructing a nested `Vm`.

use super::DirectCallSlots;
use super::frame_bank::store_slot;
use super::frame_program::FrameBytecode;
use super::ir::Bytecode;
use super::vm::{FrameState, Vm};
use super::vm_frame_bindings::{
    clear_local_initialized, is_slot_initialized, mark_local_initialized,
};
use crate::{RuntimeError, Value, function::BindingCell};

#[allow(clippy::too_many_arguments)]
pub(super) fn build_frame_state<'a>(
    handle: FrameBytecode<'a>,
    runtime: &mut crate::context::RuntimeServices,
    mut env: crate::context::ActivationContext,
    upvalues: Vec<BindingCell>,
    with_stack: Vec<Value>,
    direct_call_slots: Option<DirectCallSlots<'_>>,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> FrameState<'a> {
    let bytecode: &Bytecode = &handle;
    if env.owner_kind().is_none() {
        let saved = env.execution_state();
        let kind = if bytecode.binding_plan.scopes[0].kind == crate::binding::ScopeKind::Module {
            crate::context::OwnerKind::Module
        } else {
            crate::context::OwnerKind::Script
        };
        let receiver = if kind == crate::context::OwnerKind::Module {
            Value::Undefined
        } else {
            env.selected_global_this()
                .or_else(|| env.get("this"))
                .unwrap_or(Value::Undefined)
        };
        env.set_call_owner(crate::context::CallOwner::root(receiver, kind));
        if saved.0 == crate::context::ExecutionMode::Eval {
            env.set_execution_state(saved.0, saved.1);
        }
    }
    let (mode, _) = env.execution_state();
    if mode != crate::context::ExecutionMode::ClassKey {
        env.set_execution_state(mode, bytecode.is_strict());
    }
    if bytecode.global_scope {
        env.select_script_bindings();
    }
    #[cfg(feature = "perf-counters")]
    if std::env::var_os("QJS_CF_TRACE").is_some() {
        eprintln!(
            "CFVM params=({}) len={}",
            bytecode.parameter_names().join(","),
            bytecode.reg_code.insts.len()
        );
        if std::env::var_os("QJS_CF_TRACE").is_some_and(|v| v == "3") {
            eprintln!("CFVMCODE {:?}", bytecode.reg_code.insts);
        }
    }
    if bytecode.binding_plan.has_realm_lexicals {
        for (slot, &lexical) in bytecode.binding_plan.realm_lexical_slots.iter().enumerate() {
            if lexical && let Some(meta) = bytecode.binding_meta(slot) {
                env.declare_global_lexical(meta);
            }
        }
    }
    let is_direct_call = direct_call_slots.is_some();
    let pool = runtime.frame_stacks.general();
    #[cfg(debug_assertions)]
    pool.set_poison(runtime.binding_debug.poisoning());

    let num_locals = usize::from(bytecode.reg_code.num_locals);
    let num_registers = usize::from(bytecode.reg_code.num_registers);
    let mut regs = pool.take_registers(num_registers);
    let mut local_init_mask = 0_u128;
    let mut local_init_extra = if num_locals > 128 {
        vec![false; num_locals - 128].into_boxed_slice()
    } else {
        Box::default()
    };

    if is_direct_call {
        local_init_mask = bytecode.hoisted_mask();
        if num_locals > 128 {
            for &slot in bytecode.hoisted_slots() {
                if (slot as usize) >= 128 {
                    local_init_extra[slot as usize - 128] = true;
                }
            }
        }
    } else {
        Vm::<super::vm::InlineFrame<'_>>::initial_slots(
            bytecode,
            &env,
            &mut regs,
            &mut local_init_mask,
            &mut local_init_extra,
        );
    }

    if let Some(inputs) = call_inputs {
        seed_call_inputs(
            bytecode.parameter_slots(),
            &mut regs,
            &mut local_init_mask,
            &mut local_init_extra,
            inputs.arguments,
        );
        if let Some(slot) = bytecode.binding_plan.parameters.rest_slot {
            let array = crate::ArrayRef::new(
                env.realm(),
                inputs
                    .arguments
                    .iter()
                    .skip(inputs.function.params.positional.len())
                    .cloned()
                    .collect(),
            );
            store_slot(&mut regs[slot], Value::Array(array));
            mark_local_initialized(slot, &mut local_init_mask, &mut local_init_extra);
        }
    }
    let direct_upvalue_source = direct_call_slots
        .as_ref()
        .map(|direct_call_slots| direct_call_slots.upvalues);
    let direct_upvalues = direct_upvalue_source.map(|source| source.as_slice());
    let direct_realm_upvalue_slots = direct_call_slots
        .as_ref()
        .map_or(0, |direct_call_slots| direct_call_slots.realm_upvalue_slots);
    let (direct_readonly_upvalue_owner, direct_readonly_upvalue_slots) = direct_upvalue_source
        .and_then(|source| {
            let slots = bytecode.direct_readonly_received_upvalue_slots()?;
            let owner = source.function()?;
            (!env.has_module_imports()
                && owner.upvalues.len() == bytecode.received_upvalue_slots().len()
                && source.as_slice().len() == owner.upvalues.len())
            .then(|| (owner.clone(), slots))
        })
        .map_or((None, 0), |(owner, slots)| (Some(owner), slots));
    if let Some(direct_call_slots) = direct_call_slots {
        seed_call_inputs(
            direct_call_slots.parameter_slots,
            &mut regs,
            &mut local_init_mask,
            &mut local_init_extra,
            direct_call_slots.arguments,
        );
    }
    let (mut local_upvalues, direct_realm_binding_slots) =
        if direct_readonly_upvalue_owner.is_some() {
            (
                Vec::new(),
                Some(direct_realm_upvalue_slots & direct_readonly_upvalue_slots),
            )
        } else if is_direct_call {
            Vm::<super::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                bytecode,
                direct_upvalues.unwrap_or(&upvalues),
                direct_realm_upvalue_slots,
                &env,
            )
        } else {
            (
                Vm::<super::vm::InlineFrame<'_>>::initial_local_upvalues(
                    bytecode,
                    |slot| {
                        is_slot_initialized(slot, local_init_mask, &local_init_extra)
                            .then(|| regs[slot].clone())
                    },
                    &upvalues,
                    &env,
                ),
                None,
            )
        };
    if let Some(inputs) = call_inputs
        && let Some(slot) = bytecode.binding_plan.arguments_slot
    {
        let recipe = crate::function::ArgumentsRecipe::prepare(
            inputs,
            bytecode,
            |s| is_slot_initialized(s, local_init_mask, &local_init_extra).then(|| regs[s].clone()),
            &mut local_upvalues,
            &crate::context::Context {
                runtime,
                activation: (&mut env).into(),
                native: None,
            },
        );
        local_upvalues[slot]
            .as_ref()
            .expect("arguments cell route")
            .initialize_arguments(recipe)
            .expect("fresh arguments binding");
    }
    // A cell route owns the value; slots never retain a second copy.
    for (slot, cell) in local_upvalues.iter().enumerate() {
        if cell.is_some() {
            store_slot(&mut regs[slot], Value::Undefined);
            clear_local_initialized(slot, &mut local_init_mask, &mut local_init_extra);
        }
    }
    let authoritative_slots = Vm::<super::vm::InlineFrame<'_>>::initial_authoritative_slots(
        bytecode,
        &local_upvalues,
        &env,
    ) & !direct_readonly_upvalue_slots;
    let realm_binding_generation = env.realm().binding_cells().generation();
    let realm_binding_slots = direct_realm_binding_slots.unwrap_or_else(|| {
        Vm::<super::vm::InlineFrame<'_>>::initial_realm_binding_slots(
            bytecode,
            &local_upvalues,
            &env,
        )
    });
    let cold = (!with_stack.is_empty()).then(|| {
        let mut cold = pool.take_cold();
        cold.with_stack = with_stack;
        cold
    });
    let initialized_mutable_slots = if env.has_global_binding_root() {
        0
    } else {
        bytecode.link_frame_write_capabilities(&local_upvalues)
    };
    #[cfg(feature = "perf-counters")]
    crate::diagnostics::update(|c| {
        c.initialized_mutable_frame_routes += u64::from(initialized_mutable_slots.count_ones())
    });
    let ext = (!local_init_extra.is_empty() || !upvalues.is_empty()).then(|| {
        Box::new(super::vm::ExtendedFrameState {
            scope_instances: Default::default(),
            local_init_extra,
            upvalues: upvalues.into_boxed_slice(),
        })
    });
    let mut frame = FrameState {
        slow_flags: 0,
        reference_hooks: !handle.binding_plan.references.can_skip(&env),
        stop_at_prologue: false,
        direct_eval_with_stack: false,
        active_reference_count: 0,
        binding_scope_raw: super::vm::NO_BINDING_SCOPE,
        ip: 0,
        bytecode: handle,
        pool: Some(pool),
        regs,
        local_init_mask,
        fast_read_locals: 0,
        fast_store_locals: 0,
        fast_assign_locals: 0,
        local_upvalues: local_upvalues.into_boxed_slice(),
        initialized_mutable_slots,
        direct_readonly_upvalue_owner,
        authoritative_slots,
        realm_binding_slots,
        realm_binding_generation,
        env,
        ext,
        cold,
    };
    frame.recompute_fast_local_masks();
    let scope = frame
        .bytecode
        .binding_plan
        .pc_scopes
        .first()
        .copied()
        .unwrap_or(crate::binding::ScopeId(0));
    frame.force_binding_exposure(&runtime.binding_debug, scope);
    frame.verify_binding_authority(&runtime.binding_debug);
    frame
}

fn seed_call_inputs(
    parameter_slots: &[usize],
    regs: &mut [Value],
    local_init_mask: &mut u128,
    local_init_extra: &mut [bool],
    arguments: &[Value],
) {
    for (index, &slot) in parameter_slots.iter().enumerate() {
        if let Some(value) = arguments.get(index) {
            store_slot(&mut regs[slot], value.clone());
        } else {
            store_slot(&mut regs[slot], Value::Undefined);
        }
        mark_local_initialized(slot, local_init_mask, local_init_extra);
    }
}

impl<'a, 's> Vm<'a, 's> {
    pub(super) fn new(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
    ) -> Result<Self, RuntimeError> {
        Self::initialize_script_global_bindings(bytecode, env.realm())?;
        Ok(Self::new_with_globals(bytecode, runtime, env))
    }

    pub(super) fn new_with_globals(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
    ) -> Self {
        Self::new_with_globals_and_with_stack(bytecode, runtime, env, Vec::new())
    }

    pub(super) fn new_with_globals_and_with_stack(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        with_stack: Vec<Value>,
    ) -> Self {
        Self::new_with_globals_upvalues_and_with_stack(
            bytecode,
            runtime,
            env,
            Vec::new(),
            with_stack,
        )
    }

    pub(super) fn new_with_globals_upvalues_and_with_stack(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
    ) -> Self {
        Self::new_with_globals_upvalues_with_stack_and_direct_call_slots(
            bytecode, runtime, env, upvalues, with_stack, None,
        )
    }

    pub(super) fn new_with_globals_upvalues_with_stack_and_direct_call_slots(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
    ) -> Self {
        Self::with_frame_bytecode(
            FrameBytecode::Borrowed(bytecode),
            runtime,
            env,
            upvalues,
            with_stack,
            direct_call_slots,
            None,
        )
    }

    /// Builds a root VM over a bytecode handle.
    pub(super) fn with_frame_bytecode(
        handle: FrameBytecode<'a>,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
    ) -> Self {
        crate::diagnostics::count!(nested_vm_constructions);
        let frame = build_frame_state(
            handle,
            runtime,
            env,
            upvalues,
            with_stack,
            direct_call_slots,
            call_inputs,
        );
        let local_regs = super::frame_pool::LocalRegPool::new(std::rc::Rc::clone(
            frame.pool.as_ref().expect("built frame has pool"),
        ));
        Self {
            runtime,
            current: super::vm::InlineFrame(frame),
            frame_lifetime: std::marker::PhantomData,
            callers: Vec::new(),
            pending_frame_entry: None,
            local_regs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bytecode::{DirectCallUpvalues, ir::Local},
        eval,
    };

    fn local(name: &str, from_env: bool) -> Local {
        Local {
            name: name.to_owned(),
            compiler_temporary: false,
            hoisted: false,
            hoisted_function: false,
            parameter: false,
            catch_binding: false,
            mutable: true,
            from_env,
            sloppy_global_fallback: false,
        }
    }

    use crate::function::{DynamicBindings, new_realm};
    use std::collections::HashMap;

    fn empty_env() -> crate::context::ActivationContext {
        crate::context::ActivationContext::new(
            crate::context::CreationContext::root(new_realm(HashMap::new())),
            crate::context::ExecutionMode::Function,
        )
    }

    #[test]
    fn direct_cell_free_frame_uses_empty_upvalue_storage() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("value", false)], Vec::new());
        let env = empty_env();

        let (local_upvalues, realm_binding_slots) =
            Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                &bytecode,
                &[],
                0,
                &env,
            );

        assert!(local_upvalues.is_empty());
        assert_eq!(realm_binding_slots, Some(0));
        assert_eq!(
            Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_authoritative_slots(
                &bytecode,
                &local_upvalues,
                &env
            ),
            1
        );
    }

    #[test]
    fn direct_captured_frame_keeps_received_upvalue_storage() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("captured", true)], Vec::new());
        let env = empty_env();
        let captured = BindingCell::new(Value::Number(42.0));

        let (local_upvalues, realm_binding_slots) =
            Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                &bytecode,
                std::slice::from_ref(&captured),
                0,
                &env,
            );

        assert_eq!(local_upvalues.len(), 1);
        assert_eq!(realm_binding_slots, Some(0));
        assert!(
            local_upvalues[0]
                .as_ref()
                .is_some_and(|upvalue| upvalue.ptr_eq(&captured))
        );
    }

    #[test]
    fn direct_captured_frame_reuses_preclassified_realm_cell_slot() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("captured", true)], Vec::new());
        let realm = new_realm(HashMap::from([(
            "captured".to_owned(),
            Value::Number(42.0),
        )]));
        let env = crate::context::ActivationContext::new(
            crate::context::CreationContext::root(realm),
            crate::context::ExecutionMode::Function,
        );
        let captured = env.realm_binding_cell("captured").unwrap();

        let (local_upvalues, realm_binding_slots) =
            Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                &bytecode,
                std::slice::from_ref(&captured),
                1,
                &env,
            );

        assert_eq!(realm_binding_slots, Some(1));
        assert!(
            local_upvalues[0]
                .as_ref()
                .is_some_and(|upvalue| upvalue.ptr_eq(&captured))
        );
    }

    #[test]
    fn direct_readonly_captured_frame_shares_function_upvalues() {
        let Value::Function(function) =
            eval("(function () { let captured = 42; return function () { return captured; }; })()")
                .expect("source should evaluate")
        else {
            panic!("expected returned function");
        };
        let bytecode = function
            .bytecode
            .as_ref()
            .expect("function should have bytecode");
        let slot = *bytecode
            .received_upvalue_slots()
            .first()
            .expect("function should receive captured cell");
        let activation = empty_env();
        let mut runtime = crate::context::RuntimeServices::for_realm(activation.realm());
        let mut vm = Vm::<crate::bytecode::vm::InlineFrame<'_>>::new_with_globals_upvalues_with_stack_and_direct_call_slots(
            bytecode,
            &mut runtime,
            activation,
            Vec::new(),
            Vec::new(),
            Some(DirectCallSlots {
                parameter_slots: bytecode.parameter_slots(),
                arguments: &[],
                upvalues: DirectCallUpvalues::Function(&function),
                realm_upvalue_slots: function.realm_upvalue_slots,
            }),
        );

        assert!(vm.local_upvalues.is_empty());
        assert_eq!(vm.direct_readonly_upvalue_slots(), 1_u128 << slot);
        assert!(
            vm.direct_readonly_upvalue_owner
                .as_ref()
                .is_some_and(|owner| owner.upvalues[0].ptr_eq(&function.upvalues[0]))
        );
        assert!(!vm.slot_is_authoritative(slot));
        assert!(matches!(
            vm.load_local(slot),
            Ok(Value::Number(value)) if value == 42.0
        ));
    }

    #[test]
    fn direct_import_capture_keeps_canonical_cell_storage() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("imported", true)], Vec::new());
        let mut env = empty_env();
        let exports = DynamicBindings::new();
        exports.insert("exported".to_owned(), Value::Number(7.0));
        env.set_module_import(
            "imported".to_owned(),
            exports.clone(),
            "exported".to_owned(),
        );

        let (local_upvalues, realm_binding_slots) =
            Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                &bytecode,
                &[],
                0,
                &env,
            );

        assert_eq!(local_upvalues.len(), 1);
        assert_eq!(realm_binding_slots, Some(0));
        assert!(
            local_upvalues[0]
                .as_ref()
                .zip(exports.cell("exported").as_ref())
                .is_some_and(|(local, exported)| local.ptr_eq(exported))
        );
    }

    #[test]
    fn direct_frame_import_homonyms_preserve_own_and_received_routes() {
        let mut env = empty_env();
        let exports = DynamicBindings::new();
        exports.insert("exported".into(), Value::Number(7.0));
        env.set_module_import("name".into(), exports, "exported".into());
        let mut parameter = local("name", true);
        parameter.parameter = true;
        for own in [local("name", false), parameter] {
            let bytecode = Bytecode::new(Vec::new(), vec![own], Vec::new());
            let (cells, _) =
                Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
                    &bytecode,
                    &[],
                    0,
                    &env,
                );
            assert!(cells[0].is_none(), "own binding cannot become an import");
        }
        let bytecode = Bytecode::new(Vec::new(), vec![local("name", true)], Vec::new());
        let captured = BindingCell::new(Value::Number(42.0));
        let (cells, _) = Vm::<crate::bytecode::vm::InlineFrame<'_>>::initial_direct_local_upvalues(
            &bytecode,
            std::slice::from_ref(&captured),
            0,
            &env,
        );
        assert!(cells[0].as_ref().unwrap().ptr_eq(&captured));
    }

    #[test]
    fn top_level_loop_compiler_temporaries_stay_frame_private() {
        let script = qjs_parser::parse_script(
            "function addOne(value) { return value + 1; } var limit = 4, checksum = 0; for (var index = 0; index < limit; index++) checksum += addOne(index);",
        )
        .expect("source should parse");
        let bytecode =
            crate::bytecode::compiler::compile_script(&script).expect("source should compile");
        assert!(bytecode.locals.iter().any(|local| local.compiler_temporary));
        assert!(
            bytecode
                .hoisted_local_names()
                .all(|name| !name.starts_with("\0\0"))
        );
        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let vm = Vm::<crate::bytecode::vm::InlineFrame<'_>>::new(
            &bytecode,
            &mut vm_services,
            vm_activation,
        )
        .expect("top-level VM should initialize");
        for (slot, local) in bytecode.locals.iter().enumerate() {
            if !local.compiler_temporary {
                continue;
            }
            assert!(vm.slot_is_authoritative(slot));
            assert!(vm.local_upvalues.get(slot).is_none_or(Option::is_none));
            assert_eq!(vm.get_local(slot), Some(&Value::Undefined));
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn frame_state_and_activation_context_stay_compact() {
        let env_size = std::mem::size_of::<crate::context::ActivationContext>();
        let frame_size = std::mem::size_of::<FrameState<'_>>();
        assert!(
            env_size <= 64,
            "ActivationContext grew unexpectedly to {env_size} bytes"
        );
        assert!(
            frame_size <= 288,
            "FrameState grew unexpectedly to {frame_size} bytes"
        );
    }
}
