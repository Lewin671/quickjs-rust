//! Binding stress hooks never retain or mutate escaped storage. Force mode
//! exercises indexed cell routes through the existing VM; production paths
//! and their admission remain unchanged when the debug mode is off.
use crate::binding::{BindingKind, ScopeId, WritePolicy};
use crate::bytecode::vm::Vm;

impl Vm<'_, '_> {
    #[inline]
    pub(in crate::bytecode) fn force_binding_exposure(&mut self, id: ScopeId) {
        if !self.runtime.binding_debug.forcing() {
            return;
        }
        let owner = self.clone_current_bytecode();
        let has_global_root = self.has_global_binding_root();
        let preinit_mask = owner.binding_plan.preinit_non_tdz_mask;
        let mut current = Some(id);
        while let Some(scope_id) = current {
            let descriptor = &owner.binding_plan.scopes[scope_id.0];
            for binding in &descriptor.declarations {
                let meta = &owner.binding_plan.bindings[binding.0];
                let slot = meta.slot.0;
                let local = &owner.locals[slot];
                if meta.kind == BindingKind::Received
                    || local.compiler_temporary
                    || local.sloppy_global_fallback
                    || has_global_root && local.hoisted && !local.parameter
                {
                    continue;
                }
                if !local.hoisted
                    && !local.parameter
                    && meta.kind != BindingKind::Catch
                    && slot < u128::BITS as usize
                    && (preinit_mask & (1_u128 << slot)) != 0
                    && self.local_upvalue_cell(slot).is_none()
                {
                    // `preinit_non_tdz_mask` pre-marks non-escaping lexical slots
                    // as initialized at frame entry; clear that synthetic bit
                    // before creating a forced cell at scope entry so `const`
                    // declarations initialize the cell instead of assigning to it.
                    self.clear_local_slot(slot);
                }
                self.ensure_upvalue_for_parent_slot(slot);
            }
            current = descriptor.parent;
        }
        self.set_binding_scope(Some(id));
        self.active.slow_flags |= crate::bytecode::vm::SLOW_SCOPES;
    }

    #[inline]
    pub(in crate::bytecode) fn verify_binding_authority(&self) {
        #[cfg(debug_assertions)]
        {
            let bc = self.current_bytecode();
            let expected_store = self.active.authoritative_slots & bc.mutable_mask();
            let (expected_read, expected_assign) = if self.direct_eval_with_stack() {
                (0, 0)
            } else {
                (
                    self.active.authoritative_slots & self.active.local_init_mask,
                    expected_store & self.active.local_init_mask,
                )
            };
            let expected_flags = crate::bytecode::vm::frame_access::compute_fast_local_flags(
                crate::bytecode::vm::frame_access::all_locals_mask(bc.locals.len()),
                expected_read,
                expected_assign,
            );
            debug_assert_eq!(self.active.fast_store_locals, expected_store);
            debug_assert_eq!(self.active.fast_read_locals, expected_read);
            debug_assert_eq!(self.active.fast_assign_locals, expected_assign);
            debug_assert_eq!(self.active.fast_local_flags, expected_flags);
            debug_assert_eq!(
                (self.top_header().flags & crate::bytecode::frame_bank::CLEAN_SIMPLE) != 0,
                self.cold().is_none(),
                "CLEAN_SIMPLE flag must match cold.is_none()"
            );
            if (self.top_header().flags & crate::bytecode::frame_bank::CLEAN_SIMPLE) != 0
                && let Some(tpl) = bc.frame_template()
            {
                debug_assert_eq!(
                    self.active.local_init_mask >> 32,
                    tpl.local_init_mask >> 32,
                    "CLEAN_SIMPLE high local_init_mask bits must match template"
                );
            }
            if (self.top_header().flags & crate::bytecode::frame_bank::FAST_CAPTURED_CELLS) != 0 {
                let flags = self.top_header().flags;
                debug_assert!(
                    !self.active.has_binding_scope()
                        && !bc.contains_direct_eval()
                        && self.scope_cursor().is_none()
                        && (flags
                            & (crate::bytecode::frame_bank::HAS_GLOBAL_ROOT
                                | crate::bytecode::frame_bank::DIRECT_EVAL_WITH_STACK))
                            == 0
                        && (flags
                            & (crate::bytecode::frame_bank::READONLY_UPVALUES
                                | crate::bytecode::frame_bank::DIRECT_MUTABLE_UPVALUES))
                            != 0,
                    "FAST_CAPTURED_CELLS invariant violated"
                );
            }
            if (self.top_header().flags & crate::bytecode::frame_bank::CLEAN_GLOBAL_SCRIPT) != 0 {
                let flags = self.top_header().flags;
                debug_assert!(
                    (flags & crate::bytecode::frame_bank::HAS_GLOBAL_ROOT) != 0
                        && (flags
                            & (crate::bytecode::frame_bank::DIRECT_EVAL_WITH_STACK
                                | crate::bytecode::frame_bank::HAS_MODULE_IMPORTS))
                            == 0
                        && !bc.contains_direct_eval()
                        && !bc.has_dynamic_scope_tree()
                        && self.scope_cursor().is_none(),
                    "CLEAN_GLOBAL_SCRIPT invariant violated"
                );
            }
        }
        if !self.runtime.binding_debug.verifying() {
            return;
        }
        let bc = self.current_bytecode();
        for (slot, local) in bc.locals.iter().enumerate() {
            let Some(cell) = self.local_upvalue_cell(slot) else {
                continue;
            };
            assert!(
                !local.compiler_temporary,
                "temporary has a binding cell: {slot}"
            );
            assert!(
                !self.is_local_initialized(slot),
                "cell retains a slot copy: {} ({slot})",
                local.name
            );
            assert!(
                !self.slot_is_authoritative(slot),
                "cell and slot both authoritative: {}",
                local.name
            );
            if let Some(index) = bc.binding_plan.received_indices[slot]
                && let Some(source) = self
                    .upvalues()
                    .get(index)
                    .or_else(|| self.direct_readonly_upvalue_owner()?.upvalues.get(index))
            {
                assert!(
                    source.ptr_eq(cell),
                    "received order changed: {}",
                    local.name
                );
            }
            if local.is_received_upvalue()
                || cell.metadata().kind == BindingKind::ObjectStorage
                || self
                    .realm_binding_cell(&local.name)
                    .is_some_and(|canonical| canonical.ptr_eq(cell))
                || self.has_module_import(&local.name)
                || self.entry_scope().is_some()
                || local.name == "this"
            {
                continue;
            }
            if let Some(meta) = bc.binding_meta(slot) {
                assert_eq!(cell.metadata().name, meta.name, "metadata name: {slot}");
                let semantic_policy = |policy| match policy {
                    WritePolicy::InitializedMutable => WritePolicy::Mutable,
                    other => other,
                };
                assert_eq!(
                    semantic_policy(cell.metadata().strict_write),
                    semantic_policy(meta.strict_write),
                    "metadata policy: {slot}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    fn eval_with_policy(source: &str, force: bool) -> Result<Value, crate::RuntimeError> {
        let script = qjs_parser::parse_script(source).unwrap();
        let bytecode = crate::bytecode::compiler::compile_script(&script).unwrap();
        let mut root = crate::context::HostRoot::script();
        if let Some(global) = root.activation.realm().global_this() {
            crate::global::install_test262_host(&mut root.context(), &global);
        }
        let (mut runtime, activation) = root.into_parts();
        runtime.binding_debug = crate::binding::BindingDebug {
            verify: true,
            force,
            poison: true,
        };
        let mut vm = Vm::new(&bytecode, &mut runtime, activation)?;
        let value = vm.run()?;
        vm.drain_promise_jobs()?;
        Ok(value)
    }

    #[test]
    fn forced_exposure_keeps_nested_loop_bindings_and_rest_redeclarations() {
        for (source, expected) in [
            (
                "var p=function(){var t=0;for(let j=0;j<2;j++){var n=0;while(n++<2){if(this.q!==0.5)t+=j;}}return t;};p.call({q:1});",
                Value::number(2.0),
            ),
            (
                "function f(c,...a){eval('var b=8;');var a=(b+a);return +a;}f('s');",
                Value::number(8.0),
            ),
        ] {
            assert_eq!(eval_with_policy(source, true), Ok(expected), "{source}");
        }
    }

    #[test]
    fn verifier_uses_canonical_global_lexical_metadata_for_free_routes() {
        for source in [
            "const y=1;var f=eval('(function(){return y--;})');var err;try{f();}catch(e){err=e.name;}err+':'+y;",
            "const z=1;function f(){{let z=2;}return z--;}var err;try{f();}catch(e){err=e.name;}err+':'+z;",
        ] {
            assert_eq!(
                eval_with_policy(source, false),
                Ok(Value::string("TypeError:1".into())),
                "{source}"
            );
        }
    }

    #[test]
    fn forced_cells_and_recycled_poison_preserve_escaping_identity() {
        let crate::ValueOwned::Function(function) =
            (crate::eval("function f() { let value = 4; return () => value; } f;").unwrap())
                .into_owned()
        else {
            panic!("function");
        };
        let bytecode = function.bytecode.as_ref().unwrap();
        let slot = bytecode.local_slot("value").unwrap();
        let mut retained = Vec::new();
        let initial = crate::function::enter_indexed_activation(&function);
        let mut runtime = crate::context::RuntimeServices::for_realm(initial.realm());
        for force in [false, true, false, true] {
            let activation = crate::function::enter_indexed_activation(&function);
            runtime.binding_debug = crate::binding::BindingDebug {
                verify: true,
                force,
                poison: true,
            };
            let mut vm = Vm::new_with_globals(bytecode, &mut runtime, activation);
            // A parameterless non-generator body elides its no-op prologue
            // marker, so the body starts at pc 0.
            assert!(vm.current_bytecode().binding_plan.prologue_end.is_none());
            assert_eq!(vm.ip(), 0);
            let body_scope = vm.current_bytecode().binding_plan.pc_scopes[vm.ip()];
            vm.force_binding_exposure(body_scope);
            assert_eq!(vm.local_upvalue_cell(slot).is_some(), force);
            let Some(read) = vm.run().unwrap().into_function() else {
                panic!("reader");
            };
            let cell = vm.local_upvalue_cell(slot).unwrap().clone();
            assert!(cell.ptr_eq(&read.upvalues[0]));
            vm.verify_binding_authority();
            drop(vm);
            retained.push(cell);
        }
        for cell in retained {
            assert_eq!(cell.read(), Ok(Value::number(4.0)));
        }
    }

    #[test]
    fn direct_leaf_template_tracks_propagated_initialized_mutable_cells() {
        let crate::ValueOwned::Function(inc) = (crate::eval(
            "(function () { var count = 0; return function () { count = count + 1; return count; }; })()",
        )
        .unwrap()).into_owned() else {
            panic!("expected closure");
        };
        let bc = inc.bytecode.as_ref().expect("closure bytecode");
        let tpl = bc.frame_template().expect("frame template");
        assert_ne!(
            tpl.initialized_mutable_cells, 0,
            "propagated initialized_mutable_cells must be reflected in DirectLeafTemplate"
        );
        assert_eq!(
            eval_with_policy(
                "var inc = (function () { var count = 0; return function () { count = count + 1; return count; }; })(); inc() + inc() + inc();",
                false,
            ),
            Ok(Value::number(6.0))
        );
    }

    #[test]
    fn clean_simple_admits_realm_upvalues_and_high_hoisted_locals() {
        // Recursive top-level function capturing itself via a realm upvalue,
        // plus configurable global deletion and redefinition across calls.
        assert_eq!(
            eval_with_policy(
                "function fib(n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); } fib(8);",
                false,
            ),
            Ok(Value::number(21.0))
        );
        assert_eq!(
            eval_with_policy(
                "g = 10; function readAndMutate() { let r = g; g = r + 1; return r; } var a = readAndMutate(); delete g; g = 40; var b = readAndMutate(); a + b + g;",
                false,
            ),
            Ok(Value::number(91.0))
        );
        // Function with >32 hoisted var locals and nested calls preserves high slots.
        let mut vars = String::new();
        let mut sum = String::from("0");
        for i in 0..40 {
            vars.push_str(&format!("var v{i} = {i}; "));
            sum.push_str(&format!(" + v{i}"));
        }
        let source = format!(
            "function leaf(x) {{ return x + 1; }} function wide(n) {{ {vars} var inner = n > 0 ? wide(n - 1) : leaf(0); return inner + ({sum}); }} wide(2);"
        );
        // sum(0..40) = 780; 3 calls * 780 + 1 = 2341
        assert_eq!(eval_with_policy(&source, false), Ok(Value::number(2341.0)));
        // Function with a lexical let at slot >= 32 enforces TDZ and tracks initialization.
        let mut high_tdz = String::new();
        for i in 0..35 {
            high_tdz.push_str(&format!("var v{i} = {i}; "));
        }
        high_tdz.push_str("var err = ''; try { err = typeof late; } catch (e) { err = e.name; } let late = v34 + 1; return err + ':' + late;");
        let tdz_source = format!("function checkHighTdz() {{ {high_tdz} }} checkHighTdz();");
        assert_eq!(
            eval_with_policy(&tdz_source, false),
            Ok(Value::string("ReferenceError:35".into()))
        );
    }

    #[test]
    fn sloppy_direct_in_dispatch_and_prologue_elision_preserve_bindings_under_dual_policy() {
        let sloppy_src = r#"
            const frozenConst = 99;
            var accLog = [];
            Object.defineProperty(globalThis, "accProp", {
                get() { accLog.push("get"); return 7; },
                set(v) { accLog.push("set:" + v); },
                configurable: true
            });
            var existingGlobal = 10;
            var runner = (function() {
                let captured = 0;
                function step(mode, v) {
                    captured += v;
                    if (mode === 1) {
                        freshGlobal = captured;
                    } else if (mode === 2) {
                        existingGlobal = captured + 1;
                    } else if (mode === 3) {
                        frozenConst = v;
                    } else if (mode === 4) {
                        accProp = captured;
                    }
                    return captured;
                }
                function loop() {
                    let s = 0;
                    for (let i = 0; i < 8; i++) {
                        s += step(0, 1);
                    }
                    step(1, 2);
                    step(2, 3);
                    let constErr = "";
                    try { step(3, 4); } catch (e) { constErr = e.name; }
                    step(4, 5);
                    return [s, captured, freshGlobal, existingGlobal, constErr, frozenConst, accLog.join(",")].join("|");
                }
                return loop;
            })();
            runner();
        "#;
        // captured progression: 8*1=8 (s=36), +2=10 (freshGlobal=10), +3=13 (existingGlobal=14),
        // +4=17 (frozenConst throws TypeError), +5=22 (accProp set:22).
        let expected_sloppy = Value::string("36|22|10|14|TypeError|99|set:22".into());
        for force in [false, true] {
            assert_eq!(
                eval_with_policy(sloppy_src, force),
                Ok(expected_sloppy.clone()),
                "sloppy direct failed with force={force}"
            );
        }

        let prologue_src = r#"
            // Simple parameter captured + mutated (FunctionPrologueEnd elided at pc 0).
            function capSimple(a) {
                a += 1;
                const read = () => a;
                a += 2;
                return read();
            }
            // Parameter-expression split scope (no dynamic scope to see it).
            function paramExprSplit(a = () => b, b = 1) {
                var b = 2;
                return a() + ":" + b;
            }
            // Destructured parameter captured + mutated.
            function capDestruct([x]) {
                x += 5;
                const read = () => x;
                x += 1;
                return read();
            }
            // Rest parameter captured + mutated.
            function capRest(...xs) {
                const read = () => xs.length;
                xs.push(99);
                return read();
            }
            // arguments_body_copy (retained).
            function argBodyCopy(a = 3) {
                var arguments = 7;
                return a + arguments;
            }
            // Raw arguments staged behind the frame, more than are declared.
            function restTail(a, { b }, ...xs) {
                const read = () => a + b + xs.join("");
                a += 1;
                return read();
            }
            // Forced exposure boxes these parameters before the tail is taken.
            function restPlain(a, ...xs) {
                return a + xs.join("");
            }
            [capSimple(10), paramExprSplit(), capDestruct([4]), capRest(1, 2), argBodyCopy(),
             restTail(1, { b: 2 }, "x", "y"), restTail(1, { b: 2 }), restPlain(1, "z")].join("|");
        "#;
        let expected_prologue = Value::string("13|1:2|10|3|10|4xy|4|1z".into());
        for force in [false, true] {
            assert_eq!(
                eval_with_policy(prologue_src, force),
                Ok(expected_prologue.clone()),
                "prologue elision failed with force={force}"
            );
        }
    }

    #[test]
    fn forced_exposure_allows_preinit_non_tdz_const_and_teardown_skips_poison() {
        // Non-escaping `const` in a function with a parameter initializer is
        // pre-marked by `preinit_non_tdz_mask`; forcing a BindingCell at scope
        // entry must still leave the cell uninitialized until the declaration runs.
        let src = r#"
            function f1(c, a = 1) {
                const z = a + c;
                {
                    const w = z * 2;
                    return z + ":" + w;
                }
            }
            function f2(n) {
                let out = 0;
                for (let i = 0; i < n; i++) {
                    const k = i + 1;
                    out += k;
                }
                return out;
            }
            let reassigned = "";
            try {
                (function f3(a = 1) { const z = a; z = 2; return z; })();
            } catch (e) {
                reassigned = e.name;
            }
            [f1(3), f2(4), reassigned].join("|");
        "#;
        let expected = Value::string("4:8|10|TypeError".into());
        for force in [false, true] {
            assert_eq!(
                eval_with_policy(src, force),
                Ok(expected.clone()),
                "preinit_non_tdz const failed with force={force}"
            );
        }

        // Poisoned register slots left in recycled FrameStorage must never
        // panic when iterative teardown drains the frame storage.
        let mut poison = Value::debug_poison();
        let mut pending = Vec::new();
        crate::value::teardown::defer_if_last(&mut poison, &mut pending);
        assert!(pending.is_empty());
        assert!(poison.is_debug_poison());

        // Exercise FrameStorage::defer_children with recycled poisoned slots
        // via a generator drop path under full stress flags (verify + force + poison).
        let poison_src = r#"
            function* gen(x) {
                let a = { v: x };
                yield a.v;
                return a.v + 1;
            }
            let g = gen(7);
            let first = g.next().value;
            g = null;
            first;
        "#;
        for force in [false, true] {
            assert_eq!(eval_with_policy(poison_src, force), Ok(Value::number(7.0)));
        }
    }
}
