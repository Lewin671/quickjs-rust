//! Frame construction on contiguous [`FrameStorage`]: root script/call VMs
//! and in-place pushed synchronous JS callee frames.

use std::rc::Rc;

use crate::bytecode::DirectCallSlots;
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, CLEAN_SIMPLE, CONSTRUCT, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES,
    EXEC_STATIC_ACTIVE, FAST_CAPTURED_CELLS, HAS_AUX, HAS_GLOBAL_ROOT, HAS_INLINE_CELLS,
    HAS_MODULE_IMPORTS, HAS_OWNER, HAS_REALM_LEXICALS, LAZY_ARGUMENTS, PREFIX,
    PROMOTE_EXTRA_GLOBALS, PROMOTE_GLOBAL_SLOTS, PROMOTE_RO_UPVALUES, READONLY_UPVALUES, RECEIVER,
    REFERENCE_HOOKS, ROOT_FULL_ENV, STRICT, TARGET, store_slot,
};
use crate::bytecode::frame_program::FrameBytecode;
use crate::bytecode::ir::{
    Bytecode, FrameTemplate, TPL_FULL_FRAME_DIRECT_MUTABLE, TPL_HAS_DYNAMIC_HIGH_LOCALS,
    TPL_PROMOTE_EXTRA_GLOBALS,
};
use crate::bytecode::vm::{ActiveFrameCache, NO_BINDING_SCOPE, Vm};
use crate::bytecode::vm_frame_bindings::{
    clear_local_initialized, is_slot_initialized, mark_local_initialized,
};
use crate::{RuntimeError, Value, function::BindingCell};

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn can_use_direct_mutable_full_upvalues(
    bytecode: &Bytecode,
    tpl: &FrameTemplate,
    owner: &crate::Function,
    runtime: &crate::context::RuntimeServices,
    env: &crate::context::ActivationContext,
    upvalues: &[BindingCell],
    with_stack: &[Value],
    derived_this_cell: &Option<BindingCell>,
    extra_flags: u32,
) -> bool {
    if !tpl.has_flag(TPL_FULL_FRAME_DIRECT_MUTABLE)
        || owner.upvalues.is_empty()
        || owner.has_name_binding
        || owner.upvalues.len() != bytecode.received_upvalue_slots().len()
        || upvalues.len() != owner.upvalues.len()
        || (extra_flags & (HAS_GLOBAL_ROOT | HAS_MODULE_IMPORTS | DIRECT_EVAL_WITH_STACK)) != 0
        || derived_this_cell.is_some()
        || !with_stack.is_empty()
        || runtime.binding_debug.forcing()
        || env.entry_scope().is_some()
        || env.derived_this_cell().is_some()
        || env.has_module_live_bindings()
        || env.scope_cursor().is_some()
    {
        return false;
    }
    debug_assert!(
        upvalues
            .iter()
            .zip(&owner.upvalues)
            .all(|(a, b)| a.ptr_eq(b)),
        "full-frame direct mutable upvalues must match callee.upvalues"
    );
    true
}

#[allow(clippy::too_many_arguments)]
fn prepare_full_frame_into_storage(
    bytecode: &Bytecode,
    program_rc: Option<Rc<Bytecode>>,
    callee_prefix: Value,
    receiver_prefix: Value,
    runtime: &mut crate::context::RuntimeServices,
    env: &mut crate::context::ActivationContext,
    upvalues: Vec<BindingCell>,
    with_stack: Vec<Value>,
    direct_call_slots: Option<DirectCallSlots<'_>>,
    call_inputs: Option<crate::function::CallInputs<'_>>,
    dst: u16,
    mut extra_flags: u32,
    derived_this_cell: Option<BindingCell>,
) -> Result<ActiveFrameCache, RuntimeError> {
    runtime.group.maybe_collect_for_sync_debt();
    if env.owner_kind().is_none() {
        let saved = env.execution_state();
        let kind = if bytecode.binding_plan.scopes[0].kind == crate::binding::ScopeKind::Module {
            crate::context::OwnerKind::Module
        } else {
            crate::context::OwnerKind::Script
        };
        let receiver = if kind == crate::context::OwnerKind::Module {
            Value::undefined()
        } else {
            env.selected_global_this()
                .or_else(|| env.get("this"))
                .unwrap_or(Value::undefined())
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
        extra_flags |= HAS_REALM_LEXICALS;
        for (slot, &lexical) in bytecode.binding_plan.realm_lexical_slots.iter().enumerate() {
            if lexical && let Some(meta) = bytecode.binding_meta(slot) {
                env.declare_global_lexical(meta);
            }
        }
    }

    let is_direct_call = direct_call_slots.is_some();
    let num_locals = usize::from(bytecode.reg_code.num_locals);
    let num_registers = usize::from(bytecode.reg_code.num_registers);
    let argc = call_inputs.as_ref().map_or_else(
        || direct_call_slots.as_ref().map_or(0, |d| d.arguments.len()),
        |i| i.arguments.len(),
    );

    if env.has_global_binding_root() {
        extra_flags |= HAS_GLOBAL_ROOT;
        if !env.has_module_imports()
            && !bytecode.contains_direct_eval()
            && !bytecode.has_dynamic_scope_tree()
            && env.scope_cursor().is_none()
            && with_stack.is_empty()
        {
            extra_flags |= CLEAN_GLOBAL_SCRIPT | PROMOTE_GLOBAL_SLOTS;
        }
    }
    if env.has_module_imports() {
        extra_flags |= HAS_MODULE_IMPORTS;
    }
    if env.strict {
        extra_flags |= STRICT;
    }
    if !bytecode.binding_plan.references.can_skip(&*env) {
        extra_flags |= REFERENCE_HOOKS;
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

    if direct_readonly_upvalue_owner.is_none()
        && let Some(tpl) = bytecode.frame_template()
        && tpl.has_flag(TPL_FULL_FRAME_DIRECT_MUTABLE)
        && let Some(owner) = callee_prefix.as_function()
        && can_use_direct_mutable_full_upvalues(
            bytecode,
            tpl,
            owner,
            runtime,
            env,
            &upvalues,
            &with_stack,
            &derived_this_cell,
            extra_flags,
        )
    {
        extra_flags |= DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS;
    }

    let effective_callee_prefix = if let Some(owner) = direct_readonly_upvalue_owner {
        extra_flags |= READONLY_UPVALUES;
        if !runtime.binding_debug.forcing()
            && !bytecode.contains_direct_eval()
            && !bytecode.has_dynamic_scope_tree()
            && env.scope_cursor().is_none()
            && (extra_flags & (HAS_GLOBAL_ROOT | DIRECT_EVAL_WITH_STACK)) == 0
        {
            extra_flags |= FAST_CAPTURED_CELLS;
        }
        Value::function(owner)
    } else {
        callee_prefix
    };

    runtime.active_storage.push(
        effective_callee_prefix,
        receiver_prefix,
        None,
        num_registers,
        argc,
        dst,
        extra_flags,
    )?;

    let top = runtime.active_storage.frames.len() - 1;
    let base = runtime.active_storage.frames[top].base as usize;
    runtime.active_storage.set_frame_program(top, program_rc);

    let mut cold = runtime.frame_stacks.general().take_cold();
    let mut local_init_mask = 0_u128;
    if num_locals > 128 {
        cold.local_init_extra.resize(num_locals - 128, false);
    }

    {
        let regs = &mut runtime.active_storage.registers[base..base + num_registers];
        if is_direct_call {
            local_init_mask = bytecode.hoisted_mask() | bytecode.binding_plan.preinit_non_tdz_mask;
            if num_locals > 128 {
                for &slot in bytecode.hoisted_slots() {
                    if (slot as usize) >= 128 {
                        cold.local_init_extra[slot as usize - 128] = true;
                    }
                }
            }
        } else if (extra_flags & DIRECT_MUTABLE_UPVALUES) != 0 {
            let tpl = bytecode.frame_template().expect("checked frame template");
            Vm::initial_slots_direct_mutable(
                bytecode,
                env,
                regs,
                &mut local_init_mask,
                tpl.received_upvalue_mask,
            );
        } else {
            Vm::initial_slots(
                bytecode,
                env,
                regs,
                &mut local_init_mask,
                &mut cold.local_init_extra,
                upvalues.len(),
            );
        }

        if let Some(inputs) = call_inputs {
            seed_call_inputs(
                bytecode.parameter_slots(),
                regs,
                &mut local_init_mask,
                &mut cold.local_init_extra,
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
                store_slot(&mut regs[slot], Value::array(array));
                mark_local_initialized(slot, &mut local_init_mask, &mut cold.local_init_extra);
            }
        }

        if let Some(direct_call_slots) = direct_call_slots {
            seed_call_inputs(
                direct_call_slots.parameter_slots,
                regs,
                &mut local_init_mask,
                &mut cold.local_init_extra,
                direct_call_slots.arguments,
            );
        }
    }

    let direct_realm_binding_slots = if (extra_flags & DIRECT_MUTABLE_UPVALUES) != 0 {
        let tpl = bytecode.frame_template().expect("checked frame template");
        let owner = runtime.active_storage.registers[base - PREFIX]
            .as_function()
            .expect("checked callee function");
        Some(owner.realm_upvalue_slots & tpl.received_upvalue_mask)
    } else if (extra_flags & READONLY_UPVALUES) != 0 {
        Some(direct_realm_upvalue_slots & direct_readonly_upvalue_slots)
    } else if is_direct_call {
        Vm::initial_direct_local_upvalues_into(
            &mut cold.local_upvalues,
            bytecode,
            direct_upvalues.unwrap_or(&upvalues),
            direct_realm_upvalue_slots,
            env,
        )
    } else {
        let regs = &runtime.active_storage.registers[base..base + num_registers];
        cold.local_upvalues = Vm::initial_local_upvalues(
            bytecode,
            |slot| {
                is_slot_initialized(slot, local_init_mask, &cold.local_init_extra)
                    .then(|| regs[slot].clone())
            },
            &upvalues,
            env,
        );
        None
    };

    if let Some(inputs) = call_inputs
        && let Some(slot) = bytecode.binding_plan.arguments_slot
    {
        let mapped = {
            let regs = &runtime.active_storage.registers[base..base + num_registers];
            crate::function::ArgumentsRecipe::prepare_mapped(
                inputs,
                bytecode,
                |s| {
                    is_slot_initialized(s, local_init_mask, &cold.local_init_extra)
                        .then(|| regs[s].clone())
                },
                &mut cold.local_upvalues,
            )
        };
        let recipe = crate::function::ArgumentsRecipe::prepare(
            inputs,
            mapped,
            &crate::context::Context {
                runtime,
                activation: (&mut *env).into(),
                native: None,
            },
        );
        cold.local_upvalues[slot]
            .as_ref()
            .expect("arguments cell route")
            .initialize_arguments(recipe)
            .expect("fresh arguments binding");
    }

    // A cell route owns the value; slots never retain a second copy.
    {
        let regs = &mut runtime.active_storage.registers[base..base + num_registers];
        for (slot, cell) in cold.local_upvalues.iter().enumerate() {
            if cell.is_some() {
                store_slot(&mut regs[slot], Value::undefined());
                clear_local_initialized(slot, &mut local_init_mask, &mut cold.local_init_extra);
            }
        }
    }

    let (authoritative_slots, initialized_mutable_slots) = if (extra_flags
        & DIRECT_MUTABLE_UPVALUES)
        != 0
    {
        let tpl = bytecode.frame_template().expect("checked frame template");
        let owner = runtime.active_storage.registers[base - PREFIX]
            .as_function()
            .expect("checked callee function");
        let init_mutable = if owner.has_initialized_mutable_upvalues() {
            tpl.initialized_mutable_cells
        } else if tpl.initialized_mutable_cells != 0 {
            bytecode
                .link_direct_upvalue_write_capabilities(&owner.upvalues, tpl.received_upvalue_mask)
        } else {
            0
        };
        debug_assert_eq!(
            tpl.base_authoritative_slots,
            Vm::initial_authoritative_slots(bytecode, &cold.local_upvalues, env)
                & !tpl.received_upvalue_mask
        );
        (tpl.base_authoritative_slots, init_mutable)
    } else {
        let auth = Vm::initial_authoritative_slots(bytecode, &cold.local_upvalues, env)
            & !direct_readonly_upvalue_slots;
        let init_mutable = if env.has_global_binding_root() {
            0
        } else {
            bytecode.link_frame_write_capabilities(&cold.local_upvalues)
        };
        (auth, init_mutable)
    };
    let realm_binding_generation = env.realm().binding_cells().generation();
    let realm_binding_slots = direct_realm_binding_slots
        .unwrap_or_else(|| Vm::initial_realm_binding_slots(bytecode, &cold.local_upvalues, env));
    #[cfg(feature = "perf-counters")]
    crate::diagnostics::update(|c| {
        c.initialized_mutable_frame_routes += u64::from(initialized_mutable_slots.count_ones())
    });

    cold.local_init_mask = local_init_mask;
    cold.authoritative_slots = authoritative_slots;
    cold.initialized_mutable_slots = initialized_mutable_slots;
    cold.realm_binding_slots = realm_binding_slots;
    cold.realm_binding_generation = realm_binding_generation;
    cold.active_reference_count = 0;
    cold.binding_scope_raw = NO_BINDING_SCOPE;
    cold.upvalues = upvalues;
    cold.derived_this_cell = derived_this_cell;
    cold.with_stack = with_stack;
    runtime.active_storage.set_frame_cold(top, Some(cold));

    let mut active = ActiveFrameCache {
        slow_flags: 0,
        fast_local_flags: 0,
        active_reference_count: 0,
        binding_scope_raw: NO_BINDING_SCOPE,
        local_init_mask,
        fast_read_locals: 0,
        fast_store_locals: 0,
        fast_assign_locals: 0,
        authoritative_slots,
        initialized_mutable_slots,
        realm_binding_slots,
        realm_binding_generation,
        #[cfg(debug_assertions)]
        authority_changed_in_segment: false,
    };
    active.recompute_fast_local_masks(bytecode.mutable_mask(), bytecode.locals.len(), false);
    Ok(active)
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
            store_slot(&mut regs[slot], Value::undefined());
        }
        mark_local_initialized(slot, local_init_mask, local_init_extra);
    }
}

impl<'a, 's> Vm<'a, 's> {
    pub(in crate::bytecode) fn new(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
    ) -> Result<Self, RuntimeError> {
        Self::initialize_script_global_bindings(bytecode, env.realm())?;
        Ok(Self::new_with_globals(bytecode, runtime, env))
    }

    pub(in crate::bytecode) fn new_with_globals(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
    ) -> Self {
        Self::new_with_globals_and_with_stack(bytecode, runtime, env, Vec::new())
    }

    pub(in crate::bytecode) fn new_with_globals_and_with_stack(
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

    /// Ensures `runtime.active_storage` is ready for a new `Vm` segment and
    /// returns `boundary_depth`: `> 0` when re-entering on an already-active
    /// shared stack, or `0` when acquiring a fresh pooled `FrameStorage` for
    /// outermost host entry.
    #[inline(always)]
    pub(in crate::bytecode) fn prepare_active_storage(
        runtime: &mut crate::context::RuntimeServices,
    ) -> usize {
        let depth = runtime.active_storage.frames.len();
        if depth > 0 {
            crate::diagnostics::count!(shared_stack_callback_entries);
            depth
        } else {
            crate::diagnostics::count!(nested_vm_constructions);
            if runtime.active_storage.registers.capacity() == 0
                && runtime.active_storage.frames.capacity() == 0
            {
                let poison = runtime.binding_debug.poisoning();
                runtime.active_storage = runtime.frame_stacks.take(poison);
            }
            0
        }
    }

    pub(in crate::bytecode) fn new_with_globals_upvalues_and_with_stack(
        bytecode: &'a Bytecode,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
    ) -> Self {
        Self::with_frame_bytecode(
            FrameBytecode::Borrowed(bytecode),
            runtime,
            env,
            upvalues,
            with_stack,
            None,
            None,
        )
    }

    /// Builds a `Vm` on `runtime.active_storage` (either re-entering at
    /// `boundary_depth > 0` or acquiring a fresh pooled `FrameStorage` at
    /// `boundary_depth == 0` for host entry). Returns `Err` if pushing exceeds
    /// the frame or register limit.
    pub(in crate::bytecode) fn try_with_frame_bytecode(
        handle: FrameBytecode<'a>,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
    ) -> Result<Self, RuntimeError> {
        let boundary_depth = Self::prepare_active_storage(runtime);
        Self::try_with_storage_frame_bytecode(
            boundary_depth,
            handle,
            runtime,
            env,
            upvalues,
            with_stack,
            direct_call_slots,
            call_inputs,
        )
    }

    pub(in crate::bytecode) fn with_frame_bytecode(
        handle: FrameBytecode<'a>,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
    ) -> Self {
        Self::try_with_frame_bytecode(
            handle,
            runtime,
            env,
            upvalues,
            with_stack,
            direct_call_slots,
            call_inputs,
        )
        .expect("root frame fits in FrameStorage")
    }

    /// Builds a `Vm` owning a brand-new `FrameStorage` from `frame_stacks` into
    /// an already-stashed (empty) `runtime.active_storage`. Used exclusively by
    /// `prepare_suspended_start` for generator/async bodies that detach and
    /// retain their own `FrameStorage` across suspensions.
    pub(in crate::bytecode) fn with_new_storage_frame_bytecode(
        handle: FrameBytecode<'a>,
        runtime: &'s mut crate::context::RuntimeServices,
        env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
    ) -> Self {
        debug_assert!(runtime.active_storage.frames.is_empty());
        crate::diagnostics::count!(nested_vm_constructions);
        let poison = runtime.binding_debug.poisoning();
        runtime.active_storage = runtime.frame_stacks.take(poison);
        Self::try_with_storage_frame_bytecode(
            0,
            handle,
            runtime,
            env,
            upvalues,
            with_stack,
            direct_call_slots,
            call_inputs,
        )
        .expect("fresh root frame fits in FrameStorage")
    }

    #[allow(clippy::too_many_arguments)]
    fn try_with_storage_frame_bytecode(
        boundary_depth: usize,
        handle: FrameBytecode<'a>,
        runtime: &'s mut crate::context::RuntimeServices,
        mut env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        with_stack: Vec<Value>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
    ) -> Result<Self, RuntimeError> {
        let (root_bytecode, program_rc) = match handle {
            FrameBytecode::Borrowed(bc) => match bc.bind_ic_domain_for_root(env.realm().atoms()) {
                None => (Some(bc), None),
                Some(fresh) => (None, Some(fresh)),
            },
            FrameBytecode::Shared(rc) => {
                match rc.bind_ic_domain_for_function(env.realm().atoms()) {
                    None => (None, Some(rc)),
                    Some(fresh) => (None, Some(fresh)),
                }
            }
        };
        let active = match (root_bytecode, program_rc) {
            (Some(bc), None) => prepare_full_frame_into_storage(
                bc,
                None,
                Value::undefined(),
                Value::undefined(),
                runtime,
                &mut env,
                upvalues,
                with_stack,
                direct_call_slots,
                call_inputs,
                crate::bytecode::reg_code::NO_REG,
                ROOT_FULL_ENV,
                None,
            ),
            (None, Some(rc)) => {
                let rc_for_header = Rc::clone(&rc);
                prepare_full_frame_into_storage(
                    &rc,
                    Some(rc_for_header),
                    Value::undefined(),
                    Value::undefined(),
                    runtime,
                    &mut env,
                    upvalues,
                    with_stack,
                    direct_call_slots,
                    call_inputs,
                    crate::bytecode::reg_code::NO_REG,
                    ROOT_FULL_ENV,
                    None,
                )
            }
            _ => unreachable!("FrameBytecode has exactly one variant"),
        };
        let active = match active {
            Ok(active) => active,
            Err(err) => {
                if let Some(bc) = root_bytecode {
                    bc.release_active_root();
                }
                if boundary_depth == 0 {
                    let storage = std::mem::take(&mut runtime.active_storage);
                    runtime.frame_stacks.put(storage);
                }
                return Err(err);
            }
        };

        let mut vm = Self {
            runtime,
            root_bytecode,
            root_env: Some(Box::new(env)),
            active,
            boundary_depth,
        };
        let scope = vm
            .current_bytecode()
            .binding_plan
            .pc_scopes
            .first()
            .copied()
            .unwrap_or(crate::binding::ScopeId(0));
        vm.force_binding_exposure(scope);
        vm.verify_binding_authority();
        Ok(vm)
    }

    /// Pushes a generic (non-clean-simple) synchronous JS call or construct frame
    /// onto `self.storage`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn push_prepared_frame(
        &mut self,
        bytecode: Rc<Bytecode>,
        callee_value: Value,
        mut env: crate::context::ActivationContext,
        upvalues: Vec<BindingCell>,
        direct_call_slots: Option<DirectCallSlots<'_>>,
        call_inputs: Option<crate::function::CallInputs<'_>>,
        dst: u16,
        construct_flags: u32,
        construct_instance_or_derived: Option<Result<crate::ObjectRef, BindingCell>>,
    ) -> Result<(), RuntimeError> {
        self.flush_active_to_top();
        let (receiver_prefix, derived_this_cell, mut extra_flags) =
            match construct_instance_or_derived {
                Some(Ok(instance)) => (Value::object(instance), None, construct_flags | CONSTRUCT),
                Some(Err(cell)) => (Value::undefined(), Some(cell), construct_flags),
                None => (Value::undefined(), None, construct_flags),
            };
        let program_rc = if matches!((callee_value).view(), crate::ValueView::Function(f) if f.bytecode.is_some())
        {
            None
        } else {
            Some(Rc::clone(&bytecode))
        };
        if !receiver_prefix.is_undefined() {
            extra_flags |= RECEIVER;
        }
        let active = prepare_full_frame_into_storage(
            &bytecode,
            program_rc,
            callee_value,
            receiver_prefix,
            self.runtime,
            &mut env,
            upvalues,
            Vec::new(),
            direct_call_slots,
            call_inputs,
            dst,
            extra_flags,
            derived_this_cell,
        )?;
        let top = self.runtime.active_storage.frames.len() - 1;
        self.runtime.active_storage.set_owner(top, Box::new(env));
        self.active = active;
        if self.runtime.binding_debug.forcing() {
            let scope = self
                .current_bytecode()
                .binding_plan
                .pc_scopes
                .first()
                .copied()
                .unwrap_or(crate::binding::ScopeId(0));
            self.force_binding_exposure(scope);
        }
        self.verify_binding_authority();
        Ok(())
    }

    /// Completes pushing a direct-leaf frame whose `FrameHeader`, `prefix[0]`
    /// (`Value::Function`), and arguments were already staged onto `self.storage`.
    /// Installs `CLEAN_SIMPLE` `ActiveFrameCache` fields directly into `active`
    /// from a single borrow of `(func, tpl)` with zero stack copy, returning
    /// `Some((header_flags, initial_written))` when admitted.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn install_clean_direct_leaf_active_into(
        active: &mut ActiveFrameCache,
        func: &crate::Function,
        tpl: &FrameTemplate,
        call_plan: u16,
        forcing: bool,
    ) -> Option<(u32, u32)> {
        use crate::bytecode::vm_call_fast::{
            PLAN_CLEAN_SIMPLE, PLAN_DIRECT_MUTABLE_UPVALUES, PLAN_HAS_INLINE_CELLS,
            PLAN_LAZY_ARGUMENTS, PLAN_NO_UPVALUES, PLAN_READONLY_UPVALUES, PLAN_SLOPPY_DIRECT,
            PLAN_UPVALUE_KIND_MASK,
        };
        if forcing || (call_plan & PLAN_CLEAN_SIMPLE) == 0 {
            return None;
        }
        let kind = call_plan & PLAN_UPVALUE_KIND_MASK;
        debug_assert!(matches!(
            kind,
            PLAN_NO_UPVALUES
                | PLAN_READONLY_UPVALUES
                | PLAN_DIRECT_MUTABLE_UPVALUES
                | PLAN_SLOPPY_DIRECT
        ));
        let (kind_flag, init_mutable, realm_binding_slots) = if kind == PLAN_READONLY_UPVALUES {
            (
                READONLY_UPVALUES | FAST_CAPTURED_CELLS,
                tpl.cell_init_mutable_mask,
                func.realm_upvalue_slots & tpl.received_upvalue_mask,
            )
        } else if kind >= PLAN_DIRECT_MUTABLE_UPVALUES {
            (
                DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS,
                tpl.cell_init_mutable_mask
                    | if func.has_initialized_mutable_upvalues() {
                        tpl.initialized_mutable_cells
                    } else {
                        0_u128
                    },
                func.realm_upvalue_slots & tpl.received_upvalue_mask,
            )
        } else {
            (0_u32, tpl.cell_init_mutable_mask, 0_u128)
        };
        let strict_flag = if func.is_strict { STRICT } else { 0 };
        let promo_flag = if kind == PLAN_READONLY_UPVALUES && tpl.ro_upvalue_promotion_enabled() {
            PROMOTE_RO_UPVALUES
        } else if matches!(kind, PLAN_NO_UPVALUES | PLAN_SLOPPY_DIRECT)
            && tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS)
            && func.creation_context().imports().is_empty()
        {
            PROMOTE_EXTRA_GLOBALS
        } else {
            0
        };
        let extra_tpl_flags = if (call_plan & PLAN_HAS_INLINE_CELLS) != 0 {
            HAS_INLINE_CELLS
        } else {
            0
        } | if (call_plan & PLAN_LAZY_ARGUMENTS) != 0 {
            LAZY_ARGUMENTS
        } else {
            0
        };
        active.slow_flags = 0;
        active.fast_local_flags = tpl.fast_local_flags;
        active.active_reference_count = 0;
        active.binding_scope_raw = NO_BINDING_SCOPE;
        active.local_init_mask = tpl.local_init_mask;
        active.fast_read_locals = tpl.fast_read_locals;
        active.fast_store_locals = tpl.fast_store_locals;
        active.fast_assign_locals = tpl.fast_assign_locals;
        active.authoritative_slots = tpl.base_authoritative_slots;
        active.initialized_mutable_slots = init_mutable;
        active.realm_binding_slots = realm_binding_slots;
        active.realm_binding_generation = u64::MAX;
        Some((
            kind_flag | strict_flag | promo_flag | extra_tpl_flags | CLEAN_SIMPLE,
            tpl.local_init_mask as u32,
        ))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn install_clean_direct_leaf_active(
        &mut self,
        func: &crate::Function,
        tpl: &FrameTemplate,
        call_plan: u16,
        forcing: bool,
    ) -> Option<(u32, u32)> {
        Self::install_clean_direct_leaf_active_into(&mut self.active, func, tpl, call_plan, forcing)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn finish_direct_leaf_push(&mut self, is_clean: bool, call_plan: u16) {
        if is_clean {
            #[cfg(feature = "perf-counters")]
            if self.active.initialized_mutable_slots != 0 {
                crate::diagnostics::update(|c| {
                    c.initialized_mutable_frame_routes +=
                        u64::from(self.active.initialized_mutable_slots.count_ones())
                });
            }
            self.verify_binding_authority();
        } else {
            self.finalize_direct_leaf_push_cold(call_plan);
        }
        self.runtime.group.maybe_collect_for_sync_debt();
    }

    /// Finalizes a newly pushed shared-stack direct-leaf frame by populating
    /// `self.active` in place from `prefix[0]` without a second stack copy.
    #[inline(always)]
    pub(in crate::bytecode) fn finalize_direct_leaf_push_from_top(&mut self, call_plan: u16) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let base = self.runtime.active_storage.frames[top].base as usize;
        let forcing = self.runtime.binding_debug.forcing();
        let inline_overflow = (call_plan & crate::bytecode::vm_call_fast::PLAN_HAS_INLINE_CELLS)
            != 0
            && (self.runtime.active_storage.frames[top].flags & HAS_INLINE_CELLS) == 0;
        if inline_overflow {
            self.finish_direct_leaf_push(false, call_plan);
            return;
        }
        let clean_meta = {
            let Some(func) = (self.runtime.active_storage.registers[base - PREFIX]).as_function()
            else {
                unreachable!("direct-leaf frame carries callee function in prefix[0]");
            };
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            Self::install_clean_direct_leaf_active_into(
                &mut self.active,
                func,
                tpl,
                call_plan,
                forcing,
            )
            .map(|(add_flags, written)| {
                let (act_ptr, act_flag) = if tpl.static_active_base() {
                    let src = if (add_flags & DIRECT_MUTABLE_UPVALUES) != 0
                        && func.has_initialized_mutable_upvalues()
                    {
                        &tpl.clean_active_init_mutable
                    } else {
                        &tpl.clean_active
                    };
                    (std::ptr::from_ref(src).cast_mut(), EXEC_STATIC_ACTIVE)
                } else {
                    (std::ptr::null_mut(), 0)
                };
                (add_flags, act_flag, written, act_ptr)
            })
        };
        if let Some((add_flags, act_flag, written, act_ptr)) = clean_meta {
            let header = &mut self.runtime.active_storage.frames[top];
            let can_static = act_flag != 0 && (header.flags & (TARGET | HAS_OWNER | HAS_AUX)) == 0;
            header.flags |= add_flags | if can_static { EXEC_STATIC_ACTIVE } else { 0 };
            header.set_aux_or_written(if can_static {
                crate::bytecode::frame_bank::NO_AUX
            } else {
                written
            });
            header.active_ptr = if can_static {
                act_ptr
            } else {
                std::ptr::null_mut()
            };
            self.finish_direct_leaf_push(true, call_plan);
        } else {
            self.finish_direct_leaf_push(false, call_plan);
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn finalize_direct_leaf_push_cold(&mut self, call_plan: u16) {
        use crate::bytecode::vm_call_fast::{
            PLAN_DIRECT_MUTABLE_UPVALUES, PLAN_HAS_INLINE_CELLS, PLAN_NEEDS_REF_HOOKS,
            PLAN_NO_UPVALUES, PLAN_READONLY_UPVALUES, PLAN_SLOPPY_DIRECT, PLAN_UPVALUE_KIND_MASK,
        };
        let kind = call_plan & PLAN_UPVALUE_KIND_MASK;
        let reference_hooks = (call_plan & PLAN_NEEDS_REF_HOOKS) != 0;
        let top = self.runtime.active_storage.frames.len() - 1;
        let base = self.runtime.active_storage.frames[top].base as usize;
        let forcing = self.runtime.binding_debug.forcing();
        let mut flags = self.runtime.active_storage.frames[top].flags;
        let inline_overflow =
            (call_plan & PLAN_HAS_INLINE_CELLS) != 0 && (flags & HAS_INLINE_CELLS) == 0;

        if kind == PLAN_SLOPPY_DIRECT {
            let mut cold = self.runtime.frame_stacks.general().take_cold();
            let (
                tpl_init_mask,
                tpl_fast_read,
                tpl_fast_store,
                tpl_fast_assign,
                tpl_auth,
                tpl_fast_flags,
                ims,
                rbs,
                realm_gen,
                first_scope,
            ) = {
                let Some(func) =
                    (self.runtime.active_storage.registers[base - PREFIX]).as_function()
                else {
                    unreachable!("direct-leaf frame carries callee function in prefix[0]");
                };
                let bytecode = func.bytecode.as_deref().expect("checked bytecode");
                let tpl = bytecode.frame_template().expect("checked frame template");
                if func.is_strict {
                    flags |= STRICT;
                }
                if reference_hooks {
                    flags |= REFERENCE_HOOKS;
                }
                if !forcing
                    && tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS)
                    && func.creation_context().imports().is_empty()
                {
                    flags |= PROMOTE_EXTRA_GLOBALS;
                }
                let realm = func.creation_realm();
                let mut next_received = 0_usize;
                let mut rbs = 0_u128;
                cold.local_upvalues.clear();
                cold.local_upvalues.reserve(bytecode.locals.len());
                for (slot, local) in bytecode.locals.iter().enumerate() {
                    if local.compiler_temporary {
                        cold.local_upvalues.push(None);
                    } else if local.sloppy_global_fallback {
                        let cell = realm.cell(&local.name);
                        if cell.is_some() && slot < u128::BITS as usize {
                            rbs |= 1_u128 << slot;
                        }
                        cold.local_upvalues.push(cell);
                    } else if local.is_received_upvalue() {
                        let cell = func.upvalues.get(next_received).cloned();
                        next_received += 1;
                        if slot < u128::BITS as usize
                            && (func.realm_upvalue_slots & (1_u128 << slot)) != 0
                        {
                            rbs |= 1_u128 << slot;
                        }
                        cold.local_upvalues.push(cell);
                    } else {
                        cold.local_upvalues.push(None);
                    }
                }
                let ims = bytecode.link_frame_write_capabilities(&cold.local_upvalues);
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| {
                    c.initialized_mutable_frame_routes += u64::from(ims.count_ones())
                });
                let realm_gen = realm.binding_cells().generation();
                let first_scope = if forcing {
                    bytecode
                        .binding_plan
                        .pc_scopes
                        .first()
                        .copied()
                        .unwrap_or(crate::binding::ScopeId(0))
                } else {
                    crate::binding::ScopeId(0)
                };
                (
                    tpl.local_init_mask,
                    tpl.fast_read_locals,
                    tpl.fast_store_locals,
                    tpl.fast_assign_locals,
                    tpl.base_authoritative_slots,
                    tpl.fast_local_flags,
                    ims,
                    rbs,
                    realm_gen,
                    first_scope,
                )
            };
            cold.local_init_mask = tpl_init_mask;
            cold.authoritative_slots = tpl_auth;
            cold.initialized_mutable_slots = ims;
            cold.realm_binding_slots = rbs;
            cold.realm_binding_generation = realm_gen;
            cold.active_reference_count = 0;
            cold.binding_scope_raw = NO_BINDING_SCOPE;
            self.runtime.active_storage.frames[top].flags = flags;
            self.active = ActiveFrameCache {
                slow_flags: 0,
                fast_local_flags: tpl_fast_flags,
                active_reference_count: 0,
                binding_scope_raw: NO_BINDING_SCOPE,
                local_init_mask: tpl_init_mask,
                fast_read_locals: tpl_fast_read,
                fast_store_locals: tpl_fast_store,
                fast_assign_locals: tpl_fast_assign,
                authoritative_slots: tpl_auth,
                initialized_mutable_slots: ims,
                realm_binding_slots: rbs,
                realm_binding_generation: realm_gen,
                #[cfg(debug_assertions)]
                authority_changed_in_segment: false,
            };
            self.migrate_special_template_state_to_cold(top, &mut cold);
            self.runtime.active_storage.set_frame_cold(top, Some(cold));
            if forcing {
                self.force_binding_exposure(first_scope);
            }
            self.verify_binding_authority();
            return;
        }

        let (
            can_be_clean_simple,
            can_fast_captured,
            tpl_init_mask,
            tpl_fast_read,
            tpl_fast_store,
            tpl_fast_assign,
            tpl_auth,
            tpl_fast_flags,
            init_mutable,
            realm_binding_slots,
            realm_gen,
            first_scope,
        ) = {
            let Some(func) = (self.runtime.active_storage.registers[base - PREFIX]).as_function()
            else {
                unreachable!("direct-leaf frame carries callee function in prefix[0]");
            };
            let bytecode = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bytecode.frame_template().expect("checked frame template");
            if func.is_strict {
                flags |= STRICT;
            }
            if reference_hooks {
                flags |= REFERENCE_HOOKS;
            }
            let clean_eligible = !tpl.has_flag(TPL_HAS_DYNAMIC_HIGH_LOCALS)
                && !reference_hooks
                && !forcing
                && !inline_overflow;
            let (clean, ims, rbs) = match kind {
                PLAN_NO_UPVALUES => {
                    if !forcing
                        && tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS)
                        && func.creation_context().imports().is_empty()
                    {
                        flags |= PROMOTE_EXTRA_GLOBALS;
                    }
                    (clean_eligible, tpl.cell_init_mutable_mask, 0_u128)
                }
                PLAN_READONLY_UPVALUES => {
                    flags |= READONLY_UPVALUES;
                    if clean_eligible && tpl.ro_upvalue_promotion_enabled() {
                        flags |= PROMOTE_RO_UPVALUES;
                    }
                    let ro_slots = bytecode
                        .direct_readonly_received_upvalue_slots()
                        .expect("verified readonly upvalue slots");
                    let rbs = func.realm_upvalue_slots & ro_slots;
                    (clean_eligible, tpl.cell_init_mutable_mask, rbs)
                }
                PLAN_DIRECT_MUTABLE_UPVALUES => {
                    flags |= DIRECT_MUTABLE_UPVALUES;
                    let has_all_init = func.has_initialized_mutable_upvalues();
                    let ims = tpl.cell_init_mutable_mask
                        | if has_all_init {
                            tpl.initialized_mutable_cells
                        } else if tpl.initialized_mutable_cells != 0 {
                            bytecode.link_direct_upvalue_write_capabilities(
                                &func.upvalues,
                                tpl.received_upvalue_mask,
                            )
                        } else {
                            0
                        };
                    #[cfg(feature = "perf-counters")]
                    crate::diagnostics::update(|c| {
                        c.initialized_mutable_frame_routes += u64::from(ims.count_ones())
                    });
                    let rbs = func.realm_upvalue_slots & tpl.received_upvalue_mask;
                    (
                        clean_eligible && (has_all_init || tpl.initialized_mutable_cells == 0),
                        ims,
                        rbs,
                    )
                }
                _ => unreachable!("verified fast call plan"),
            };
            let realm_gen = u64::MAX;
            let can_fast_captured =
                !forcing && !bytecode.has_dynamic_scope_tree() && !bytecode.contains_direct_eval();
            let first_scope = if forcing {
                bytecode
                    .binding_plan
                    .pc_scopes
                    .first()
                    .copied()
                    .unwrap_or(crate::binding::ScopeId(0))
            } else {
                crate::binding::ScopeId(0)
            };
            (
                clean,
                can_fast_captured,
                tpl.local_init_mask,
                tpl.fast_read_locals,
                tpl.fast_store_locals,
                tpl.fast_assign_locals,
                tpl.base_authoritative_slots,
                tpl.fast_local_flags,
                ims,
                rbs,
                realm_gen,
                first_scope,
            )
        };

        self.active = ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags: tpl_fast_flags,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_init_mask: tpl_init_mask,
            fast_read_locals: tpl_fast_read,
            fast_store_locals: tpl_fast_store,
            fast_assign_locals: tpl_fast_assign,
            authoritative_slots: tpl_auth,
            initialized_mutable_slots: init_mutable,
            realm_binding_slots,
            realm_binding_generation: realm_gen,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        };

        if can_be_clean_simple {
            flags |= CLEAN_SIMPLE;
            if (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0 {
                flags |= FAST_CAPTURED_CELLS;
            }
            let (act_ptr, act_flag) = {
                let Some(func) =
                    (self.runtime.active_storage.registers[base - PREFIX]).as_function()
                else {
                    unreachable!("direct-leaf frame carries callee function in prefix[0]");
                };
                let tpl = func
                    .bytecode
                    .as_deref()
                    .expect("checked bytecode")
                    .frame_template()
                    .expect("checked frame template");
                if tpl.static_active_base() && (flags & (TARGET | HAS_OWNER | HAS_AUX)) == 0 {
                    let src = if (flags & DIRECT_MUTABLE_UPVALUES) != 0
                        && func.has_initialized_mutable_upvalues()
                    {
                        &tpl.clean_active_init_mutable
                    } else {
                        &tpl.clean_active
                    };
                    (std::ptr::from_ref(src).cast_mut(), EXEC_STATIC_ACTIVE)
                } else {
                    (std::ptr::null_mut(), 0)
                }
            };
            let header = &mut self.runtime.active_storage.frames[top];
            header.flags = flags | act_flag;
            header.set_aux_or_written(if act_flag != 0 {
                crate::bytecode::frame_bank::NO_AUX
            } else {
                tpl_init_mask as u32
            });
            header.active_ptr = act_ptr;
        } else {
            if can_fast_captured && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0 {
                flags |= FAST_CAPTURED_CELLS;
            }
            let mut cold = self.runtime.frame_stacks.general().take_cold();
            cold.local_init_mask = tpl_init_mask;
            cold.authoritative_slots = tpl_auth;
            cold.initialized_mutable_slots = init_mutable;
            cold.realm_binding_slots = realm_binding_slots;
            cold.realm_binding_generation = realm_gen;
            cold.active_reference_count = 0;
            cold.binding_scope_raw = NO_BINDING_SCOPE;
            self.runtime.active_storage.frames[top].flags =
                flags & !(CLEAN_SIMPLE | EXEC_STATIC_ACTIVE);
            if inline_overflow {
                let bc = {
                    let func = self.runtime.active_storage.registers[base - PREFIX]
                        .as_function()
                        .expect("checked callee function");
                    std::rc::Rc::clone(func.bytecode.as_ref().expect("checked bytecode"))
                };
                let tpl = bc.frame_template().expect("checked frame template");
                crate::bytecode::vm_call_fast::populate_cold_cells_for_frame(
                    &mut self.runtime.active_storage,
                    &mut cold,
                    base,
                    tpl,
                    &bc,
                );
            }
            self.migrate_special_template_state_to_cold(top, &mut cold);
            self.runtime.active_storage.set_frame_cold(top, Some(cold));
        }

        if forcing {
            self.force_binding_exposure(first_scope);
        }
        self.verify_binding_authority();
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
            Vm::initial_direct_local_upvalues(&bytecode, &[], 0, &env);

        assert!(local_upvalues.is_empty());
        assert_eq!(realm_binding_slots, Some(0));
        assert_eq!(
            Vm::initial_authoritative_slots(&bytecode, &local_upvalues, &env),
            1
        );
    }

    #[test]
    fn direct_captured_frame_keeps_received_upvalue_storage() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("captured", true)], Vec::new());
        let env = empty_env();
        let captured = BindingCell::new(Value::number(42.0));

        let (local_upvalues, realm_binding_slots) =
            Vm::initial_direct_local_upvalues(&bytecode, std::slice::from_ref(&captured), 0, &env);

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
            Value::number(42.0),
        )]));
        let env = crate::context::ActivationContext::new(
            crate::context::CreationContext::root(realm),
            crate::context::ExecutionMode::Function,
        );
        let captured = env.realm_binding_cell("captured").unwrap();

        let (local_upvalues, realm_binding_slots) =
            Vm::initial_direct_local_upvalues(&bytecode, std::slice::from_ref(&captured), 1, &env);

        assert_eq!(realm_binding_slots, Some(1));
        assert!(
            local_upvalues[0]
                .as_ref()
                .is_some_and(|upvalue| upvalue.ptr_eq(&captured))
        );
    }

    #[test]
    fn direct_readonly_captured_frame_shares_function_upvalues() {
        let crate::ValueOwned::Function(function) = (eval(
            "(function () { let captured = 42; return function () { return captured; }; })()",
        )
        .expect("source should evaluate"))
        .into_owned() else {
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
        let mut vm = Vm::with_frame_bytecode(
            FrameBytecode::Borrowed(bytecode),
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
            None,
        );

        assert!(vm.cold().is_none_or(|c| c.local_upvalues.is_empty()));
        assert_eq!(vm.direct_readonly_upvalue_slots(), 1_u128 << slot);
        assert!(
            vm.direct_readonly_upvalue_owner()
                .is_some_and(|owner| owner.upvalues[0].ptr_eq(&function.upvalues[0]))
        );
        assert!(!vm.slot_is_authoritative(slot));
        assert!(matches!(
            vm.load_local(slot).as_ref().map(|v| v.view()),
            Ok(crate::ValueView::Number(value)) if value == 42.0
        ));
    }

    #[test]
    fn direct_import_capture_keeps_canonical_cell_storage() {
        let bytecode = Bytecode::new(Vec::new(), vec![local("imported", true)], Vec::new());
        let mut env = empty_env();
        let exports = DynamicBindings::new();
        exports.insert("exported".to_owned(), Value::number(7.0));
        env.set_module_import(
            "imported".to_owned(),
            exports.clone(),
            "exported".to_owned(),
        );

        let (local_upvalues, realm_binding_slots) =
            Vm::initial_direct_local_upvalues(&bytecode, &[], 0, &env);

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
        exports.insert("exported".into(), Value::number(7.0));
        env.set_module_import("name".into(), exports, "exported".into());
        let mut parameter = local("name", true);
        parameter.parameter = true;
        for own in [local("name", false), parameter] {
            let bytecode = Bytecode::new(Vec::new(), vec![own], Vec::new());
            let (cells, _) = Vm::initial_direct_local_upvalues(&bytecode, &[], 0, &env);
            assert!(cells[0].is_none(), "own binding cannot become an import");
        }
        let bytecode = Bytecode::new(Vec::new(), vec![local("name", true)], Vec::new());
        let captured = BindingCell::new(Value::number(42.0));
        let (cells, _) =
            Vm::initial_direct_local_upvalues(&bytecode, std::slice::from_ref(&captured), 0, &env);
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
        let vm = Vm::new(&bytecode, &mut vm_services, vm_activation)
            .expect("top-level VM should initialize");
        for (slot, local) in bytecode.locals.iter().enumerate() {
            if !local.compiler_temporary {
                continue;
            }
            assert!(vm.slot_is_authoritative(slot));
            assert!(vm.local_upvalue_cell(slot).is_none());
            assert_eq!(vm.get_local(slot), Some(&Value::undefined()));
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn frame_header_and_activation_context_stay_compact() {
        let env_size = std::mem::size_of::<crate::context::ActivationContext>();
        let frame_size = std::mem::size_of::<crate::bytecode::frame_bank::ExecFrame>();
        assert!(
            env_size <= 64,
            "ActivationContext grew unexpectedly to {env_size} bytes"
        );
        assert_eq!(frame_size, 64, "ExecFrame must stay 64 bytes");
    }
}
