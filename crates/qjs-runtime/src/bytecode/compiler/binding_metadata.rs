//! Finish immutable scope metadata from the existing compiler's declarations.
//! Descriptors share the executable body's slot and received-cell ordering.

use crate::bytecode::ir::Bytecode;

impl Bytecode {
    pub(in crate::bytecode) fn from_compiler(
        compiler: crate::bytecode::compiler::Compiler,
        parameters: Option<(Vec<usize>, &qjs_ast::FunctionParams)>,
        global_lexical_names: Vec<String>,
    ) -> Self {
        let arguments_body_copy = compiler.arguments_body_copy;
        let lexical_arguments = !compiler.arguments_owner && compiler.arguments_demand();
        let maybe_uninitialized_this = compiler.maybe_uninitialized_this
            || !compiler.arguments_owner
            || compiler.direct_eval_source;
        let references = compiler.references;
        let enclosing_dynamic_scope = compiler.enclosing_dynamic_scope;
        let (slots, params) = match parameters {
            Some((slots, params)) => (Some(slots), Some(params)),
            None => (None, None),
        };
        let mut code = compiler.code;
        crate::bytecode::compiler_regions::route_jumps(&mut code);
        let mut bytecode = Self::build_from_ops(
            compiler.constants,
            compiler.locals,
            code,
            compiler.global_scope,
            global_lexical_names,
            compiler.strict,
            compiler.is_generator,
            slots,
            Some((compiler.scope_plan, compiler.direct_eval_source)),
            |bytecode, code| {
                bytecode.binding_plan.needs_lexical_arguments = lexical_arguments;
                bytecode.binding_plan.maybe_uninitialized_this = maybe_uninitialized_this;
                if let Some((source, target)) = arguments_body_copy {
                    bytecode.binding_plan.arguments_body_copy = Some((source, target));
                    bytecode.binding_plan.cell_slots.push(target);
                    bytecode.binding_plan.cell_slots.sort_unstable();
                    bytecode.binding_plan.cell_slots.dedup();
                }
                if let Some(params) = params {
                    bytecode.binding_plan.parameters =
                        crate::bytecode::binding_plan::ParameterInfo::compile(bytecode, params);
                }
                bytecode.binding_plan.references =
                    crate::bytecode::reference_plan::ReferencePlan::compile(
                        bytecode,
                        code,
                        references,
                        enclosing_dynamic_scope,
                    );
                if !bytecode.global_scope && !bytecode.is_direct_eval_code() {
                    use crate::binding::BindingKind;
                    let allow_params = !bytecode.binding_plan.dynamic_scope_tree;
                    bytecode.binding_plan.indexed_cells = bytecode
                        .binding_plan
                        .bindings
                        .iter()
                        .filter(|meta| {
                            meta.slot.0 < 128
                                && !meta.deletable
                                && meta.name != "arguments"
                                && (matches!(
                                    meta.kind,
                                    BindingKind::Var
                                        | BindingKind::Lexical
                                        | BindingKind::Catch
                                        | BindingKind::Function
                                ) || (allow_params && meta.kind == BindingKind::Parameter))
                                && !bytecode.locals[meta.slot.0].is_received_upvalue()
                                && !bytecode.locals[meta.slot.0].sloppy_global_fallback
                        })
                        .fold(0, |mask, meta| mask | (1_u128 << meta.slot.0));
                }
                crate::bytecode::binding_boundaries::lower(
                    code,
                    &mut bytecode.binding_plan,
                    bytecode.locals.len(),
                );
            },
        );
        crate::bytecode::binding_writes::finish(&mut bytecode);
        bytecode
    }

    pub(crate) fn scope_descriptors(&self) -> std::rc::Rc<crate::binding::ScopeDescriptors> {
        self.binding_plan.scopes.clone()
    }

    pub(crate) fn scope_declarations(
        &self,
        scope: crate::binding::ScopeId,
    ) -> impl Iterator<Item = crate::binding::BindingMetaRef> + '_ {
        self.binding_plan.scopes[scope.0]
            .declarations
            .iter()
            .map(|&id| crate::binding::BindingMetaRef {
                owner: self.binding_plan.bindings.clone(),
                id,
            })
    }

    pub(crate) fn mark_script_lexical_routes(&mut self) {
        if let Some(root) = self.binding_plan.scopes.first() {
            for &id in &root.declarations {
                let meta = &self.binding_plan.bindings[id.0];
                if meta.kind == crate::binding::BindingKind::Lexical {
                    self.binding_plan.realm_lexical_slots[meta.slot.0] = true;
                    if meta.slot.0 < u128::BITS as usize {
                        self.binding_plan.realm_lexical_mask |= 1_u128 << meta.slot.0;
                    }
                    self.binding_plan.has_realm_lexicals = true;
                }
            }
        }
    }

    pub(crate) fn binding_meta(&self, slot: usize) -> Option<crate::binding::BindingMetaRef> {
        self.binding_plan
            .local_bindings
            .get(slot)
            .copied()
            .flatten()
            .map(|id| crate::binding::BindingMetaRef {
                owner: self.binding_plan.bindings.clone(),
                id,
            })
    }

    /// Consumes the declaration identities recorded by this body's compiler.
    /// No syntax is reparsed and no live values enter this plan.
    pub(in crate::bytecode) fn install_scope_plan(
        &mut self,
        mut builder: crate::binding::ScopePlanBuilder,
        eval_declarations: bool,
        code_len: usize,
    ) {
        use crate::binding::{
            BindingId, BindingKind, BindingMeta, InitPolicy, LocalSlot, WritePolicy,
        };
        let mut bindings = Vec::new();
        let mut slots = vec![None; self.locals.len()];
        let mut declarations = vec![Vec::new(); builder.scopes.len()];
        for (slot, local) in self.locals.iter().enumerate() {
            if local.compiler_temporary || local.name == "this" {
                continue;
            }
            let declaration = builder
                .declaration_by_slot
                .get(slot)
                .copied()
                .flatten()
                .map(|index| &builder.declarations[index]);
            if declaration.is_none() && local.name.starts_with('\0') {
                continue;
            }
            let id = BindingId(bindings.len());
            slots[slot] = Some(id);
            let name = declaration.map_or_else(|| local.name.clone(), |(name, _, _)| name.clone());
            let kind = if local.is_received_upvalue() {
                BindingKind::Received
            } else if builder
                .implicit_arguments
                .is_some_and(|implicit| implicit.0 == slot)
            {
                BindingKind::Arguments
            } else if local.parameter {
                BindingKind::Parameter
            } else if local.catch_binding {
                BindingKind::Catch
            } else if local.hoisted_function {
                BindingKind::Function
            } else if local.hoisted {
                BindingKind::Var
            } else {
                BindingKind::Lexical
            };
            if !(local.is_received_upvalue()
                || local.sloppy_global_fallback
                || self.global_scope && local.hoisted)
            {
                let scope = declaration.map_or(builder.variable, |(_, _, scope)| *scope);
                let descriptor = &mut builder.scopes[scope.0];
                if self.global_scope && scope.0 == 0 && kind == BindingKind::Lexical {
                    self.binding_plan.realm_lexical_slots[slot] = true;
                    if slot < u128::BITS as usize {
                        self.binding_plan.realm_lexical_mask |= 1_u128 << slot;
                    }
                    self.binding_plan.has_realm_lexicals = true;
                }
                declarations[scope.0].push(id);
                descriptor.lookup.insert(name.clone(), id);
            }
            if kind == BindingKind::Arguments {
                self.binding_plan.arguments_slot = Some(slot);
                self.binding_plan.cell_slots.push(slot);
                self.binding_plan.dynamic_cell_slots.push(slot);
                self.binding_plan.initial_slots[slot] =
                    crate::bytecode::binding_plan::InitialSlot::Arguments;
            }
            if name == "arguments" && kind == BindingKind::Lexical {
                self.binding_plan.initial_slots[slot] =
                    crate::bytecode::binding_plan::InitialSlot::Empty;
            }
            bindings.push(BindingMeta {
                id,
                name,
                kind,
                mutable: local.mutable,
                strict_write: if local.mutable {
                    WritePolicy::Mutable
                } else {
                    WritePolicy::Throw
                },
                deletable: eval_declarations && local.hoisted && !local.parameter,
                initialization: if local.parameter {
                    InitPolicy::Parameter
                } else if local.hoisted || kind == BindingKind::Arguments {
                    InitPolicy::Undefined
                } else {
                    InitPolicy::Uninitialized
                },
                slot: LocalSlot(slot),
            });
        }
        self.binding_plan.cell_slots.sort_unstable();
        self.binding_plan.cell_slots.dedup();
        self.binding_plan.dynamic_cell_slots.sort_unstable();
        self.binding_plan.dynamic_cell_slots.dedup();
        let mut root_ordinals = vec![None; self.locals.len()];
        for (ordinal, id) in declarations[0].iter().enumerate() {
            root_ordinals[bindings[id.0].slot.0] = Some(ordinal);
        }
        self.binding_plan.root_ordinals = root_ordinals.into_boxed_slice();
        self.binding_plan.bindings =
            std::rc::Rc::new(crate::binding::BindingMetadata(bindings.into_boxed_slice()));
        self.binding_plan.local_bindings = slots.into_boxed_slice();
        self.binding_plan.cell_slots.retain(|&slot| {
            self.binding_plan.local_bindings[slot].is_some() || self.locals[slot].name == "this"
        });
        self.binding_plan.dynamic_cell_slots.retain(|&slot| {
            self.binding_plan.local_bindings[slot].is_some() || self.locals[slot].name == "this"
        });
        for (scope, bindings) in builder.scopes.iter_mut().zip(declarations) {
            scope.declarations = bindings.into_boxed_slice();
        }
        self.binding_plan.scopes = std::rc::Rc::new(crate::binding::ScopeDescriptors(
            builder.scopes.into_boxed_slice(),
        ));
        builder
            .pc_scopes
            .resize(code_len, *builder.active.last().expect("root scope"));
        self.binding_plan.pc_scopes = builder.pc_scopes.into_boxed_slice();
        self.binding_plan.exposure = crate::binding::EvalExposurePlan {
            sites: builder.sites.into_boxed_slice(),
        };
        self.binding_plan.validate(self.locals.len(), code_len);
    }
}
