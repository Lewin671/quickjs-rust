//! Immutable activation preparation, shared by every instance of a body.
//!
//! Plans contain slot indices and syntax facts, never values or cell identities.
//! Realm, module, mapped-arguments and dynamic-scope cells are resolved by the
//! activation that owns them. Nested code is already prepared at construction.

use qjs_ast::{BindingPattern, FunctionParams};

use super::ir::{Bytecode, Local, Op};
use super::ir_class::{ClassElementDef, ClassPrivateElementDef};

#[derive(Clone, Copy, Debug)]
pub(super) enum InitialSlot {
    Empty,
    Undefined,
    Receiver,
    Arguments,
    ReceiverOrUndefined,
    IncomingOrUndefined,
    IncomingOrRealm,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ParameterInfo {
    pub(super) direct_seedable: bool,
    pub(super) rest_slot: Option<usize>,
    pub(super) mapped_slots: Box<[Option<usize>]>,
}

impl ParameterInfo {
    pub(super) fn compile(bytecode: &Bytecode, params: &FunctionParams) -> Self {
        Self {
            mapped_slots: bytecode
                .parameter_slots()
                .iter()
                .map(|&slot| {
                    (params.is_simple()
                        && !bytecode.locals[slot].compiler_temporary
                        && !bytecode.locals[slot].name.is_empty())
                    .then_some(slot)
                })
                .collect(),
            direct_seedable: params.rest.is_none()
                && params
                    .positional
                    .iter()
                    .all(|element| matches!(element.binding, BindingPattern::Identifier { .. })),
            rest_slot: params.rest.as_deref().map(|rest| {
                bytecode
                    .local_slot(&crate::function::rest_parameter_binding_name(rest))
                    .expect("compiler declares the rest argument slot")
            }),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct BindingPlan {
    pub(super) references: super::reference_plan::ReferencePlan,
    pub(super) self_name: Option<std::rc::Rc<crate::binding::FunctionNamePlan>>,
    pub(super) scopes: std::rc::Rc<crate::binding::ScopeDescriptors>,
    pub(super) pc_scopes: Box<[crate::binding::ScopeId]>,
    pub(super) bindings: std::rc::Rc<crate::binding::BindingMetadata>,
    pub(super) root_ordinals: Box<[Option<usize>]>,
    pub(super) local_bindings: Box<[Option<crate::binding::BindingId>]>,
    pub(super) realm_lexical_slots: Box<[bool]>,
    pub(super) has_realm_lexicals: bool,
    pub(super) exposure: crate::binding::EvalExposurePlan,
    pub(super) received: Box<[super::binding_captures::CaptureRoute]>,
    pub(super) received_writes: u128,
    pub(super) initialized_mutable_cells: u128,
    pub(super) indexed_cells: u128,
    pub(super) received_indices: Box<[Option<usize>]>,
    pub(super) initial_slots: Vec<InitialSlot>,
    pub(super) cell_slots: Vec<usize>,
    /// Sorted, deduplicated set of local slots in this body that may ever be
    /// promoted to or backed by a `BindingCell` (covering `Op::NewFunction`,
    /// `Op::NewClass` methods/fields/static-blocks/private-members/inner-name,
    /// `arguments` / mapped parameters, realm lexicals, direct-eval roots, and
    /// module live bindings). Populated after `link_children` + `finalize_ops`.
    pub(super) escaping_slots: Vec<usize>,
    pub(super) dynamic_cell_slots: Vec<usize>,
    pub(super) sloppy_global_slots: Vec<usize>,
    pub(super) module_live_candidates: Vec<usize>,
    pub(super) parameters: ParameterInfo,
    pub(super) arguments_slot: Option<usize>,
    pub(super) arguments_body_copy: Option<(usize, usize)>,
    pub(super) dynamic_scope_tree: bool,
    pub(super) needs_receiver: bool,
    pub(super) maybe_uninitialized_this: bool,
    pub(super) needs_lexical_owner: bool,
    pub(super) needs_lexical_arguments: bool,
    pub(super) reads_new_target: bool,
    pub(super) prologue_end: Option<usize>,
}

impl BindingPlan {
    pub(super) fn compile(bytecode: &Bytecode, code: &[Op]) -> Self {
        let initial_slots = bytecode
            .locals
            .iter()
            .map(|local| {
                if local.compiler_temporary {
                    InitialSlot::Undefined
                } else if local.hoisted && bytecode.global_scope {
                    InitialSlot::Empty
                } else if !local.from_env && crate::function::is_call_frame_binding(&local.name) {
                    if local.hoisted {
                        InitialSlot::ReceiverOrUndefined
                    } else {
                        InitialSlot::Receiver
                    }
                } else if local.from_env {
                    if local.hoisted {
                        InitialSlot::IncomingOrUndefined
                    } else if crate::function::is_call_frame_binding(&local.name) {
                        InitialSlot::Receiver
                    } else {
                        InitialSlot::IncomingOrRealm
                    }
                } else if local.hoisted {
                    InitialSlot::Undefined
                } else {
                    InitialSlot::Empty
                }
            })
            .collect();
        let mut cell_slots =
            super::upvalue_resolver::resolve_upvalues(&bytecode.locals, code).cell_slots;
        cell_slots.sort_unstable();
        cell_slots.dedup();
        let mut dynamic_cell_slots = cell_slots.clone();
        dynamic_cell_slots.extend(bytecode.locals.iter().enumerate().filter_map(
            |(slot, local)| {
                (!(local.compiler_temporary
                    || local.sloppy_global_fallback
                    || bytecode.global_scope && local.hoisted))
                    .then_some(slot)
            },
        ));
        dynamic_cell_slots.sort_unstable();
        dynamic_cell_slots.dedup();
        let dynamic_scope_tree = dynamic_code(code);
        Self {
            references: super::reference_plan::ReferencePlan::default(),
            self_name: None,
            scopes: std::rc::Rc::default(),
            pc_scopes: Box::default(),
            bindings: std::rc::Rc::default(),
            root_ordinals: Box::default(),
            local_bindings: Box::default(),
            realm_lexical_slots: vec![false; bytecode.locals.len()].into_boxed_slice(),
            has_realm_lexicals: false,
            exposure: crate::binding::EvalExposurePlan::default(),
            received: vec![
                super::binding_captures::CaptureRoute::Named;
                bytecode.received_upvalue_slots().len()
            ]
            .into_boxed_slice(),
            received_writes: 0,
            initialized_mutable_cells: 0,
            indexed_cells: 0,
            received_indices: {
                let mut indices = vec![None; bytecode.locals.len()];
                for (index, &slot) in bytecode.received_upvalue_slots().iter().enumerate() {
                    indices[slot] = Some(index);
                }
                indices.into_boxed_slice()
            },
            initial_slots,
            cell_slots,
            escaping_slots: Vec::new(),
            dynamic_cell_slots,
            sloppy_global_slots: bytecode
                .locals
                .iter()
                .enumerate()
                .filter_map(|(slot, local)| {
                    (!local.compiler_temporary && local.sloppy_global_fallback).then_some(slot)
                })
                .collect(),
            module_live_candidates: bytecode
                .locals
                .iter()
                .enumerate()
                .filter_map(|(slot, local)| {
                    (!local.compiler_temporary && bytecode.local_slot(&local.name) == Some(slot))
                        .then_some(slot)
                })
                .collect(),
            // Expression thunks (notably field initializers) have no parameter
            // AST. Their empty list still satisfies the existing leaf contract.
            arguments_slot: None,
            arguments_body_copy: None,
            parameters: ParameterInfo {
                direct_seedable: bytecode.parameter_slots().is_empty(),
                ..ParameterInfo::default()
            },
            dynamic_scope_tree,
            needs_lexical_arguments: false,
            needs_lexical_owner: bytecode.uses_lexical_this()
                || bytecode.contains_super_operation()
                || bytecode.contains_direct_eval()
                || code.iter().any(|op| {
                    matches!(op, Op::LoadNewTarget)
                        || matches!(op, Op::NewFunction { lexical_this: true, bytecode, .. }
                        if bytecode.needs_lexical_owner())
                }),
            needs_receiver: bytecode.uses_lexical_this()
                || bytecode.contains_super_operation()
                || nested_receiver(code)
                || dynamic_scope_tree,
            maybe_uninitialized_this: false,
            prologue_end: code
                .iter()
                .position(|op| matches!(op, Op::FunctionPrologueEnd)),
            reads_new_target: code.iter().any(|op| matches!(op, Op::LoadNewTarget)),
        }
    }
}

/// Only these children execute with the enclosing receiver. Ordinary functions,
/// methods, field initializers and static blocks establish their own receiver;
/// their own plans account for any deferred keys or arrows nested inside them.
fn nested_receiver(code: &[Op]) -> bool {
    code.iter().any(|op| match op {
        Op::NewFunction {
            lexical_this: true,
            bytecode,
            ..
        } => bytecode.needs_call_receiver(),
        _ => false,
    })
}

pub(super) fn dynamic_code(code: &[Op]) -> bool {
    code.iter().any(|op| {
        matches!(
            op,
            Op::CallDirectEval { .. }
                | Op::CallDirectEvalSpread { .. }
                | Op::EnterWith
                | Op::ExitWith
        )
    }) || code.iter().any(|op| match op {
        Op::NewFunction { bytecode, .. } => bytecode.has_dynamic_scope_tree(),
        Op::NewClass { definition } => {
            definition.constructor.bytecode.has_dynamic_scope_tree()
                || definition.elements.iter().any(element_dynamic)
                || definition.private_elements.iter().any(private_dynamic)
        }
        _ => false,
    })
}

fn element_dynamic(element: &ClassElementDef) -> bool {
    match element {
        ClassElementDef::Method(def) => def.bytecode.has_dynamic_scope_tree(),
        ClassElementDef::Field(def) => def
            .initializer
            .as_ref()
            .is_some_and(|init| init.bytecode.has_dynamic_scope_tree()),
        ClassElementDef::Private(def) => private_dynamic(def),
        ClassElementDef::StaticBlock(def) => def.bytecode.has_dynamic_scope_tree(),
    }
}

fn private_dynamic(element: &ClassPrivateElementDef) -> bool {
    match element {
        ClassPrivateElementDef::Field { initializer, .. } => initializer
            .as_ref()
            .is_some_and(|init| init.bytecode.has_dynamic_scope_tree()),
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => def.bytecode.has_dynamic_scope_tree(),
    }
}

/// The existing global-name index includes descendant unresolved operations;
/// positional captures already retain their canonical selected cells.
impl Bytecode {
    pub(super) fn references_free_name_tree(&self, name: &str) -> bool {
        self.global_names()
            .binary_search_by(|candidate| candidate.as_str().cmp(name))
            .is_ok()
    }
}

impl BindingPlan {
    /// Computes the complete sorted, deduplicated set of local slots that can
    /// ever be promoted to or backed by a `BindingCell`, across all nested
    /// functions, classes, `arguments` mappings, realm/module bindings, and
    /// direct-eval roots. Must be called after `link_children` and
    /// `finalize_ops`.
    pub(super) fn compute_escaping_slots(
        &mut self,
        code: &[Op],
        locals: &[Local],
        is_function_body: bool,
    ) {
        use super::binding_captures::CaptureRoute;

        let mut escaping = self.cell_slots.clone();
        let record_child =
            |escaping: &mut Vec<usize>, child: &Bytecode, lexical_captures: &[(String, usize)]| {
                for &(_, slot) in lexical_captures {
                    escaping.push(slot);
                }
                for route in &child.binding_plan.received {
                    if let CaptureRoute::ParentLocal(slot) = *route {
                        escaping.push(slot.0);
                    }
                }
            };
        let record_private = |escaping: &mut Vec<usize>, def: &ClassPrivateElementDef| match def {
            ClassPrivateElementDef::Field { initializer, .. } => {
                if let Some(init) = initializer {
                    record_child(escaping, &init.bytecode, &init.lexical_captures);
                }
            }
            ClassPrivateElementDef::Method { def, .. }
            | ClassPrivateElementDef::Getter { def, .. }
            | ClassPrivateElementDef::Setter { def, .. } => {
                record_child(escaping, &def.bytecode, &def.lexical_captures);
            }
        };

        for op in code {
            match op {
                Op::NewFunction {
                    bytecode,
                    lexical_captures,
                    ..
                } => record_child(&mut escaping, bytecode, lexical_captures),
                Op::NewClass { definition } => {
                    if let Some(slot) = definition.name_slot {
                        escaping.push(slot);
                    }
                    record_child(
                        &mut escaping,
                        &definition.constructor.bytecode,
                        &definition.constructor.lexical_captures,
                    );
                    for element in &definition.elements {
                        match element {
                            ClassElementDef::Method(def) => {
                                record_child(&mut escaping, &def.bytecode, &def.lexical_captures);
                            }
                            ClassElementDef::Field(def) => {
                                if let Some(init) = &def.initializer {
                                    record_child(
                                        &mut escaping,
                                        &init.bytecode,
                                        &init.lexical_captures,
                                    );
                                }
                            }
                            ClassElementDef::StaticBlock(def) => {
                                record_child(&mut escaping, &def.bytecode, &def.lexical_captures);
                            }
                            ClassElementDef::Private(def) => record_private(&mut escaping, def),
                        }
                    }
                    for def in &definition.private_elements {
                        record_private(&mut escaping, def);
                    }
                }
                _ => {}
            }
        }

        if let Some(slot) = self.arguments_slot {
            escaping.push(slot);
            for mapped in self.parameters.mapped_slots.iter().flatten().copied() {
                escaping.push(mapped);
            }
        }
        if let Some((_, target)) = self.arguments_body_copy {
            escaping.push(target);
        }
        if !is_function_body && let Some(root_scope) = self.scopes.first() {
            for &slot in &self.module_live_candidates {
                if let Some(local) = locals.get(slot)
                    && root_scope
                        .lookup
                        .get(&local.name)
                        .is_some_and(|id| self.bindings[id.0].slot.0 == slot)
                {
                    escaping.push(slot);
                }
            }
        }
        for (slot, ordinal) in self.root_ordinals.iter().enumerate() {
            if ordinal.is_some() {
                escaping.push(slot);
            }
        }
        for (slot, &is_realm) in self.realm_lexical_slots.iter().enumerate() {
            if is_realm {
                escaping.push(slot);
            }
        }
        for (slot, local) in locals.iter().enumerate() {
            if local.is_received_upvalue() || local.sloppy_global_fallback {
                escaping.push(slot);
            }
        }
        escaping.sort_unstable();
        escaping.dedup();
        self.escaping_slots = escaping;
    }

    /// Returns `true` if `slot` can ever be backed by or promoted to a
    /// `BindingCell` during execution of this body (including via direct `eval`
    /// or `with` anywhere in the dynamic scope tree).
    #[inline]
    pub(super) fn slot_may_escape_to_cell(&self, slot: usize, local: &Local) -> bool {
        self.dynamic_scope_tree
            || local.is_received_upvalue()
            || local.sloppy_global_fallback
            || self.realm_lexical_slots.get(slot).copied().unwrap_or(false)
            || self.escaping_slots.binary_search(&slot).is_ok()
    }

    pub(super) fn validate(&self, slots: usize, code_len: usize) {
        use crate::binding::{BindingKind, InitPolicy, WritePolicy};
        for (index, binding) in self.bindings.iter().enumerate() {
            debug_assert_eq!(binding.id.0, index);
            debug_assert!(binding.slot.0 < slots);
            debug_assert!(!binding.name.starts_with("\0\0"));
            debug_assert_eq!(
                binding.mutable,
                matches!(
                    binding.strict_write,
                    WritePolicy::Mutable | WritePolicy::InitializedMutable
                )
            );
            debug_assert!(
                !binding.deletable
                    || matches!(binding.kind, BindingKind::Var | BindingKind::Function)
            );
            debug_assert_eq!(
                binding.initialization == InitPolicy::Parameter,
                binding.kind == BindingKind::Parameter
            );
        }
        for (index, scope) in self.scopes.iter().enumerate() {
            debug_assert_eq!(scope.id.0, index);
            debug_assert!(scope.parent.is_none_or(|parent| parent.0 < index));
            debug_assert!(scope.variable_target.0 < self.scopes.len());
        }
        for site in &self.exposure.sites {
            debug_assert!(site.pc < code_len);
            debug_assert!(site.scopes.iter().all(|scope| scope.0 < self.scopes.len()));
        }
    }
}

#[cfg(test)]
mod tests;
