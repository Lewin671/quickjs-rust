//! Function parameter prologue compilation.
//!
//! A call seeds the raw arguments into the slots of the parameters themselves.
//! A non-simple list binds its parameters in order, so an initializer could
//! find a later parameter already holding its argument instead of in its TDZ.
//! Only then does the prologue move the arguments aside and clear the slots;
//! otherwise nothing can tell, and a default is just a test of the slot
//! ([`Compiler::initializer_may_read_unbound_parameter`]).

use qjs_ast::{BinaryOp, BindingPattern, Expr, FunctionParams, ObjectBindingPropertyKey, VarKind};

use crate::{
    RuntimeError,
    function::{
        parameter_argument_binding_name, parameter_binding_name,
        rest_parameter_argument_binding_name, rest_parameter_binding_name,
    },
};

use crate::bytecode::{compiler::Compiler, ir::Op};

/// ContainsExpression for formal parameters, distinct from IsSimpleParameterList.
/// Rest and bare patterns are non-simple without requiring a second var holder.
pub(in crate::bytecode) fn contains_expressions(params: &FunctionParams) -> bool {
    fn pattern(binding: &BindingPattern) -> bool {
        match binding {
            BindingPattern::Identifier { .. } => false,
            BindingPattern::Array { elements, rest, .. } => {
                elements
                    .iter()
                    .flatten()
                    .any(|e| e.default.is_some() || pattern(&e.binding))
                    || rest.as_deref().is_some_and(pattern)
            }
            BindingPattern::Object {
                properties, rest, ..
            } => {
                properties.iter().any(|p| {
                    p.default.is_some()
                        || matches!(p.key, qjs_ast::ObjectBindingPropertyKey::Computed(_))
                        || pattern(&p.binding)
                }) || rest.as_deref().is_some_and(pattern)
            }
        }
    }
    params
        .positional
        .iter()
        .any(|e| e.default.is_some() || pattern(&e.binding))
        || params.rest.as_deref().is_some_and(pattern)
}

/// One step of parameter binding initialization, in evaluation order.
enum BindingStep<'a> {
    Evaluate(&'a Expr),
    Bind(&'a str),
}

fn binding_steps<'a>(
    binding: &'a BindingPattern,
    default: Option<&'a Expr>,
    steps: &mut Vec<BindingStep<'a>>,
) {
    steps.extend(default.map(BindingStep::Evaluate));
    match binding {
        BindingPattern::Identifier { name, .. } => steps.push(BindingStep::Bind(name)),
        BindingPattern::Array { elements, rest, .. } => {
            for element in elements.iter().flatten() {
                binding_steps(&element.binding, element.default.as_ref(), steps);
            }
            if let Some(rest) = rest {
                binding_steps(rest, None, steps);
            }
        }
        BindingPattern::Object {
            properties, rest, ..
        } => {
            for property in properties {
                if let ObjectBindingPropertyKey::Computed(key) = &property.key {
                    steps.push(BindingStep::Evaluate(key));
                }
                binding_steps(&property.binding, property.default.as_ref(), steps);
            }
            if let Some(rest) = rest {
                binding_steps(rest, None, steps);
            }
        }
    }
}

/// Whether `text` could refer to `name`: it occurs somewhere and is not part of
/// a longer ASCII identifier. Property names, strings and comments count too.
fn text_may_mention(text: &str, name: &str) -> bool {
    let continues =
        |c: Option<&u8>| c.is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$');
    let bytes = text.as_bytes();
    text.match_indices(name).any(|(start, _)| {
        let before = start.checked_sub(1).and_then(|index| bytes.get(index));
        !continues(before) && !continues(bytes.get(start + name.len()))
    })
}

impl Compiler {
    /// Whether an initializer or computed key, or a closure it creates, might
    /// refer to a parameter that is bound after it. Decided on source text, so
    /// the answer errs towards `true`; so do direct eval, escapes and missing
    /// source.
    pub(in crate::bytecode) fn initializer_may_read_unbound_parameter(
        &self,
        params: &FunctionParams,
    ) -> bool {
        let mut steps = Vec::new();
        for element in &params.positional {
            binding_steps(&element.binding, element.default.as_ref(), &mut steps);
        }
        if let Some(rest) = &params.rest {
            binding_steps(rest, None, &mut steps);
        }
        let mut unbound = Vec::new();
        steps.iter().rev().any(|step| match step {
            BindingStep::Bind(name) => {
                unbound.push(*name);
                false
            }
            BindingStep::Evaluate(expr) => {
                let span = expr.span();
                let Some(text) = self.source.get(span.start..span.end) else {
                    return true;
                };
                self.source_is_wtf16
                    || text.is_empty()
                    || text.contains('\\')
                    || text.contains("eval")
                    || unbound.iter().any(|name| text_may_mention(text, name))
            }
        })
    }

    /// Checks the claim above against what was compiled: nothing in the
    /// prologue touches a parameter before the store that binds it.
    #[cfg(debug_assertions)]
    pub(in crate::bytecode) fn assert_parameters_bound_before_use(&self, params: &FunctionParams) {
        use crate::bytecode::ir::LocalSlotAccess;

        let mut unbound: crate::value::name_hash::NameMap<usize, String> =
            crate::value::name_hash::NameMap::default();
        for element in &params.positional {
            if let BindingPattern::Identifier { name, .. } = &element.binding {
                if element.default.is_some() {
                    unbound.insert(self.resolve_local_slot(name).expect("slot"), name.clone());
                }
            } else {
                for name in element.binding.names() {
                    let slot = self.resolve_local_slot(&name).expect("slot");
                    unbound.insert(slot, name);
                }
            }
        }
        for name in params.rest.iter().flat_map(|rest| rest.names()) {
            if !matches!(
                params.rest.as_deref(),
                Some(BindingPattern::Identifier { .. })
            ) {
                let slot = self.resolve_local_slot(&name).expect("slot");
                unbound.insert(slot, name);
            }
        }
        let mut default_tests = unbound.clone();
        for op in &self.code {
            if let Op::NewFunction(func) = op {
                for local in func
                    .bytecode
                    .locals
                    .iter()
                    .filter(|l| l.is_received_upvalue())
                {
                    assert!(
                        !unbound.values().any(|name| *name == local.name),
                        "a parameter initializer captured the unbound parameter {}",
                        local.name
                    );
                }
            }
            op.for_each_local_slot_access(|slot, access| match access {
                LocalSlotAccess::InitStore => {
                    unbound.remove(&slot);
                }
                // The one read that is ours: is the argument `undefined`?
                LocalSlotAccess::ObserveRead if default_tests.remove(&slot).is_some() => {}
                _ => assert!(
                    !unbound.contains_key(&slot),
                    "a parameter initializer observed the unbound parameter {slot}"
                ),
            });
        }
    }

    /// Moves identifier parameters aside and clears their real slots when an
    /// initializer might look at one too early. Default initializers then observe
    /// the parameter environment's TDZ while still retaining the original
    /// argument values for ordered binding initialization.
    pub(in crate::bytecode) fn snapshot_parameter_arguments(
        &mut self,
        params: &FunctionParams,
    ) -> Result<(), RuntimeError> {
        let mut cleared = Vec::new();
        for (index, element) in params.positional.iter().enumerate() {
            let BindingPattern::Identifier { name, .. } = &element.binding else {
                continue;
            };
            let slot = self
                .resolve_local_slot(name)
                .expect("identifier parameter slot should be declared before snapshots");
            let raw_slot = self.local_slot(&parameter_argument_binding_name(index), true);
            self.emit(Op::LoadLocalOrUndefined(slot));
            self.emit(Op::StoreLocal(raw_slot));
            self.emit(Op::ClearLocal(slot));
            cleared.push(slot);
        }
        if let Some(rest) = &params.rest
            && let BindingPattern::Identifier { name, .. } = rest.as_ref()
        {
            let slot = self
                .resolve_local_slot(name)
                .expect("rest parameter slot should be declared before snapshots");
            let raw_slot = self.local_slot(&rest_parameter_argument_binding_name(), true);
            self.emit(Op::LoadLocalOrUndefined(slot));
            self.emit(Op::StoreLocal(raw_slot));
            self.emit(Op::ClearLocal(slot));
            cleared.push(slot);
        }
        for name in params.names() {
            let slot = self
                .resolve_local_slot(&name)
                .expect("parameter binding declared");
            if !cleared.contains(&slot) {
                self.emit(Op::ClearLocal(slot));
                cleared.push(slot);
            }
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_parameter_bindings(
        &mut self,
        params: &FunctionParams,
        snapshot: bool,
    ) -> Result<(), RuntimeError> {
        for (index, element) in params.positional.iter().enumerate() {
            if let BindingPattern::Identifier { name, .. } = &element.binding {
                let slot = self
                    .resolve_local_slot(name)
                    .expect("parameter slot should be declared before defaults");
                if snapshot {
                    let value_slot = self
                        .resolve_local_slot(&parameter_argument_binding_name(index))
                        .expect("parameter argument snapshot should be declared");
                    match &element.default {
                        Some(default) => {
                            self.emit(Op::LoadLocal(value_slot));
                            self.emit_load_undefined();
                            self.emit(Op::Binary(BinaryOp::StrictEq));
                            let skip_default = self.emit(Op::JumpIfFalse(usize::MAX));
                            self.emit(Op::Pop);
                            self.compile_named_expr(default, name)?;
                            self.emit(Op::StoreLocal(slot));
                            let done = self.emit(Op::Jump(usize::MAX));
                            let skip_target = self.code.len();
                            self.patch_jump(skip_default, skip_target);
                            self.emit(Op::Pop);
                            self.emit(Op::LoadLocal(value_slot));
                            self.emit(Op::StoreLocal(slot));
                            let done_target = self.code.len();
                            self.patch_jump(done, done_target);
                        }
                        None => {
                            self.emit(Op::LoadLocal(value_slot));
                            self.emit(Op::StoreLocal(slot));
                        }
                    }
                } else if let Some(default) = &element.default {
                    self.emit(Op::LoadLocal(slot));
                    self.emit_load_undefined();
                    self.emit(Op::Binary(BinaryOp::StrictEq));
                    let skip_default = self.emit(Op::JumpIfFalse(usize::MAX));
                    self.emit(Op::Pop);
                    self.compile_named_expr(default, name)?;
                    self.emit(Op::StoreLocal(slot));
                    let done = self.emit(Op::Jump(usize::MAX));
                    let skip_target = self.code.len();
                    self.patch_jump(skip_default, skip_target);
                    self.emit(Op::Pop);
                    let done_target = self.code.len();
                    self.patch_jump(done, done_target);
                }
            } else {
                let binding_name = parameter_binding_name(&element.binding, index);
                let slot = self
                    .resolve_local_slot(&binding_name)
                    .expect("parameter pattern slot should be declared before bindings");
                self.emit(Op::LoadLocal(slot));
                self.compile_binding_default(
                    element.default.as_ref(),
                    crate::bytecode::compiler_binding::binding_inferred_name(&element.binding),
                )?;
                self.compile_binding_initializer(&element.binding, VarKind::Var)?;
            }
        }
        if let Some(rest) = &params.rest
            && snapshot
            && let BindingPattern::Identifier { name, .. } = rest.as_ref()
        {
            let slot = self
                .resolve_local_slot(name)
                .expect("rest parameter slot should be declared before bindings");
            let raw_slot = self
                .resolve_local_slot(&rest_parameter_argument_binding_name())
                .expect("rest parameter argument snapshot should be declared");
            self.emit(Op::LoadLocal(raw_slot));
            self.emit(Op::StoreLocal(slot));
        } else if let Some(rest) = &params.rest
            && !matches!(rest.as_ref(), BindingPattern::Identifier { .. })
        {
            let binding_name = rest_parameter_binding_name(rest);
            let slot = self
                .resolve_local_slot(&binding_name)
                .expect("rest parameter pattern slot should be declared before bindings");
            self.emit(Op::LoadLocal(slot));
            self.compile_binding_initializer(rest, VarKind::Var)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::bytecode::reg_code::RegOp;

    /// Raw arguments move aside only when an initializer, or a closure it creates,
    /// could look at a parameter that is not bound yet.
    #[test]
    fn parameter_snapshot_is_kept_only_for_an_observable_unbound_parameter() {
        let snapshots = |params: &str| {
            let script = qjs_parser::parse_script(&format!("function f({params}) {{ return 0; }}"))
                .expect("script should parse");
            let top =
                crate::bytecode::compiler::compile_script(&script).expect("script should compile");
            let function = &top.reg_code.functions[0].bytecode;
            // Either a slot holds the moved argument or a pattern's name is cleared.
            let snapshot = function
                .locals
                .iter()
                .any(|local| local.name.contains("argument"));
            let cleared = function
                .reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::ClearLocal);
            snapshot || cleared
        };
        for params in [
            "a = 1",
            "a, b = a, c = b",
            "a, b = () => a",
            "{ a, b = a }, c = a + b",
            "{ x: a = 1 }, [b = a, ...c] = [a]",
            "k, { [k]: v }",
            "aa = 1, b = aa, a",
            "a = 1, ...r",
        ] {
            assert!(!snapshots(params), "{params}");
        }
        for params in [
            "a = a",
            "a = b, b",
            "a = () => b, b",
            "a = function () { return class { [b] = 1 } }, b",
            "a = (b = 1), b",
            "a = `${b}`, b",
            "a = { b }, b",
            "a = \\u0062, b",
            "a = eval('1'), b",
            "{ a = b, b }",
            "{ [k]: v }, k",
            "[a = b], [b]",
            "a = r, ...r",
            "{ a = r }, ...[r]",
        ] {
            assert!(snapshots(params), "{params}");
        }
    }
}
