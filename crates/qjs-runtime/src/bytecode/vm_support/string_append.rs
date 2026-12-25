//! String concatenation that extends the left operand's buffer in place.
//!
//! JavaScript strings are immutable, so a buffer may be grown only while it
//! is uniquely held. Before a compound string assignment the handlers here
//! drop the engine-internal copies of the old value (the local slot, its
//! cell, the realm mirror); the store that
//! follows restores the binding. A reference JavaScript can reach is never
//! dropped: it keeps the string shared and forces a copy.

use qjs_ast::BinaryOp;

use crate::{JsString, RuntimeError, Value, operations, value::JsStringBuilder};

use crate::bytecode::{
    reg_code::{RegCode, RegInst, RegOp},
    vm::Vm,
};

impl Vm<'_, '_> {
    /// Drops only engine-internal mirrors before a compound string assignment.
    /// The following store bytecode restores the binding immediately, across any
    /// intervening `Dup` or `BindingBoundary` checkpoints. Any real JavaScript
    /// alias keeps the Rc shared and therefore immutable.
    pub(in crate::bytecode) fn prepare_compound_string_reuse(
        &mut self,
        expected: &crate::JsString,
    ) -> bool {
        if self.active.active_reference_count != 0 {
            return false;
        }
        let bytecode = self.clone_current_bytecode();
        let reg_code = &bytecode.reg_code;
        let mut store_ip = self.ip();
        while let Some(inst) = reg_code.insts.get(store_ip) {
            if matches!(inst.op, RegOp::Dup | RegOp::BindingBoundary) {
                store_ip += 1;
            } else {
                break;
            }
        }
        match reg_code.insts.get(store_ip) {
            Some(inst) if inst.op == RegOp::AssignLocal => {
                self.detach_matching_local_string(inst.a as usize, expected)
            }
            Some(inst)
                if matches!(inst.op, RegOp::StoreGlobalStrict | RegOp::StoreGlobalSloppy) =>
            {
                let name = &reg_code.strings[inst.imm as usize];
                self.detach_matching_realm_string(name, expected)
            }
            Some(inst) if inst.op == RegOp::StoreLocalOrGlobalSloppy => {
                let name = &reg_code.strings[inst.imm as usize];
                self.detach_matching_local_string(inst.b as usize, expected)
                    || self.detach_matching_realm_string(name, expected)
            }
            _ => false,
        }
    }

    pub(in crate::bytecode) fn prepare_fused_local_string_reuse(
        &mut self,
        slot: usize,
        expected: &crate::JsString,
    ) -> bool {
        if self.active.active_reference_count != 0 {
            return false;
        }
        self.detach_matching_local_string(slot, expected)
    }

    pub(in crate::bytecode) fn prepare_fused_global_string_reuse(
        &mut self,
        name: &str,
        fallback_local_slot: Option<usize>,
        expected: &crate::JsString,
    ) -> bool {
        if self.active.active_reference_count != 0 {
            return false;
        }
        if let Some(slot) = fallback_local_slot
            && self.detach_matching_local_string(slot, expected)
        {
            return true;
        }
        self.detach_matching_realm_string(name, expected)
    }

    fn detach_matching_local_string(&mut self, slot: usize, expected: &crate::JsString) -> bool {
        if self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot) {
            return false;
        }
        let Some(local_meta) = self.current_bytecode().locals.get(slot) else {
            return false;
        };
        let name = local_meta.name.as_str();
        if !local_meta.mutable
            || self.has_module_import(name)
            || self.realm().cell(name).is_some_and(|c| {
                c.metadata().kind == crate::binding::BindingKind::Lexical && !c.metadata().mutable
            })
            || self.local_slot_targets_non_writable_global(slot, name)
        {
            return false;
        }
        if self.slot_is_authoritative(slot)
            && let Some(local) = self.get_local_mut(slot)
            && matches!(local.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
        {
            *local = Value::undefined();
            return true;
        }
        self.detach_matching_shared_string(slot, expected)
    }

    fn detach_matching_shared_string(&mut self, slot: usize, expected: &crate::JsString) -> bool {
        if self.direct_eval_with_stack() {
            return false;
        }
        let Some(cell) = self.local_upvalue_cell(slot).cloned() else {
            return false;
        };
        let matches = cell.with_value(|value| {
            matches!(value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
        });
        if matches != Some(true) {
            return false;
        }

        let (realm_cell, global_this) = {
            let name = self.current_bytecode().locals[slot].name.as_str();
            let realm_cell = self
                .realm_binding_cell(name)
                .is_some_and(|canonical| canonical.ptr_eq(&cell));
            let global_this =
                if realm_cell && cell.metadata().kind != crate::binding::BindingKind::Lexical {
                    self.cached_global_this()
                } else {
                    None
                };
            if let Some(property) = global_this
                .as_ref()
                .and_then(|global_this| global_this.own_property(name))
                && (property.is_accessor() || !property.writable)
            {
                return false;
            }
            (realm_cell, global_this)
        };

        if cell.assign(Value::undefined(), false).is_err() {
            return false;
        }
        if let Some(local) = self.get_local_mut(slot)
            && matches!(local.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
        {
            *local = Value::undefined();
        }
        if realm_cell && let Some(global_this) = global_this {
            let name = self.current_bytecode().locals[slot].name.as_str();
            match global_this.write_existing_own_data_property_if(
                name,
                &Value::undefined(),
                |value| {
                    matches!(value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
                },
            ) {
                crate::value::OwnDataPropertyWrite::Written
                | crate::value::OwnDataPropertyWrite::ReadOnly => {}
                crate::value::OwnDataPropertyWrite::NeedsSlowPath => {
                    if global_this.own_property(name).is_some_and(|property| {
                        matches!(property.value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
                    }) {
                        global_this.set(name.to_owned(), Value::undefined());
                    }
                }
            }
        }
        true
    }

    fn detach_matching_realm_string(&mut self, name: &str, expected: &crate::JsString) -> bool {
        let local_slot = self.current_bytecode().local_slot(name);
        if self.has_module_import(name)
            || self.realm().cell(name).is_some_and(|c| {
                c.metadata().kind == crate::binding::BindingKind::Lexical && !c.metadata().mutable
            })
            || local_slot.is_some_and(|slot| {
                let local = &self.current_bytecode().locals[slot];
                !(self.current_bytecode().global_scope && local.hoisted && !local.parameter)
                    && self.is_local_initialized(slot)
            })
        {
            return false;
        }
        let realm_matches = self.realm().get_value(name).is_some_and(|value| {
            matches!(value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
        });
        if !realm_matches {
            return false;
        }
        let global_this = self.cached_global_this();
        if let Some(property) = global_this
            .as_ref()
            .and_then(|global_this| global_this.own_property(name))
            && (property.is_accessor() || !property.writable)
        {
            return false;
        }
        let cell = self.realm_binding_cell(name);
        if let Some(cell) = &cell
            && cell.with_value(|value| {
                matches!(value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
            }) != Some(true)
        {
            return false;
        }
        let lexical = cell
            .as_ref()
            .is_some_and(|cell| cell.metadata().kind == crate::binding::BindingKind::Lexical);
        if let Some(cell) = cell
            && cell.assign(Value::undefined(), false).is_err()
        {
            return false;
        }
        if let Some(slot) = local_slot
            && let Some(local) = self.get_local_mut(slot)
            && matches!(local.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
        {
            *local = Value::undefined();
        }
        if !lexical && let Some(global_this) = global_this {
            match global_this.write_existing_own_data_property_if(
                name,
                &Value::undefined(),
                |value| {
                    matches!(value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
                },
            ) {
                crate::value::OwnDataPropertyWrite::Written
                | crate::value::OwnDataPropertyWrite::ReadOnly => {}
                crate::value::OwnDataPropertyWrite::NeedsSlowPath => {
                    if global_this.own_property(name).is_some_and(|property| {
                        matches!(property.value.view(), crate::ValueView::String(current) if crate::JsString::ptr_eq(current, expected))
                    }) {
                        global_this.set(name.to_owned(), Value::undefined());
                    }
                }
            }
        }
        true
    }

    pub(in crate::bytecode) fn run_string_append_op(
        &mut self,
        inst: RegInst,
        reg_code: &RegCode,
    ) -> Result<(), RuntimeError> {
        let (result, discard) = match inst.op {
            RegOp::AppendStringLiteralLocal => {
                let suffix = &reg_code.append_strings[inst.imm as usize];
                let discard = inst.flags & 1 != 0;
                (
                    self.append_string_literal_local(inst.b as usize, suffix, discard),
                    discard,
                )
            }
            RegOp::AppendStringLiteralGlobal => {
                let site = &reg_code.append_globals[inst.imm as usize];
                let is_strict = inst.flags & 1 != 0;
                let discard = inst.flags & 2 != 0;
                (
                    self.append_string_literal_global(&site.name, &site.value, is_strict, discard),
                    discard,
                )
            }
            _ => unreachable!("string append dispatcher received a non-append opcode"),
        };
        if let Some(value) = self.handle_runtime_result(result)?
            && !discard
        {
            self.write_reg(inst.a, value);
        }
        Ok(())
    }

    fn append_string_literal_local(
        &mut self,
        slot: usize,
        suffix: &JsString,
        discard: bool,
    ) -> Result<Value, RuntimeError> {
        let local_meta = self
            .current_bytecode()
            .locals
            .get(slot)
            .cloned()
            .ok_or_else(|| RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".to_owned(),
            })?;
        if let Some(cell) = self.local_upvalue_cell(slot)
            && (cell.metadata().kind == crate::binding::BindingKind::Lexical
                || !self
                    .realm_binding_cell(&local_meta.name)
                    .is_some_and(|canonical| canonical.ptr_eq(cell)))
            && !self.has_module_import(&local_meta.name)
            && let Some(result) = cell.try_assign_in_place(
                self.execution_is_strict(),
                |value| value.is_string(),
                |value| {
                    let Some(string) = value.as_js_string_mut() else {
                        unreachable!("admitted string")
                    };
                    string.append_in_place(suffix);
                    if discard {
                        Value::undefined()
                    } else {
                        value.clone()
                    }
                },
            )?
        {
            return Ok(result);
        }
        if local_meta.mutable && self.slot_is_authoritative(slot) {
            if let Some(string) = (self.get_local_mut(slot)).and_then(Value::as_js_string_mut) {
                string.append_in_place(suffix);
                return Ok(if discard {
                    Value::undefined()
                } else {
                    Value::string(string.clone())
                });
            }
        }
        let left = self.load_local(slot)?;
        let suffix_val = Value::string(suffix.clone());
        let result = if crate::bytecode::vm_ops::is_non_reentrant_primitive(&left) {
            let mut context = self.context();
            operations::eval_binary(left, BinaryOp::Add, suffix_val, &mut context)?
        } else {
            self.with_context(|context| {
                operations::eval_binary(left, BinaryOp::Add, suffix_val, context)
            })?
        };
        self.assign_local(slot, result.clone())?;
        Ok(result)
    }

    fn append_string_literal_global(
        &mut self,
        name: &str,
        suffix: &JsString,
        is_strict: bool,
        discard: bool,
    ) -> Result<Value, RuntimeError> {
        let cell = self.realm().cell(name);
        let lexical = cell
            .as_ref()
            .is_some_and(|cell| cell.metadata().kind == crate::binding::BindingKind::Lexical);
        let global_this = if lexical {
            None
        } else {
            let global = self.cached_global_this();
            if !global
                .as_ref()
                .and_then(|global| global.own_property(name))
                .is_some_and(|property| !property.is_accessor() && property.writable)
            {
                return self.append_string_literal_global_via_store(name, suffix, is_strict);
            }
            global
        };
        if let Some(cell) = cell {
            // Detach engine-internal mirrors (globalThis and any vestigial
            // local slot) before mutating the cell's JsString so unique
            // buffers extend in place in amortized O(1) instead of copying.
            let cell_has_string = cell.with_value(|v| v.is_string()) == Some(true);
            if !lexical
                && cell_has_string
                && cell.metadata().mutable
                && let Some(global_this) = &global_this
            {
                cell.with_value(|cv| {
                    if let crate::ValueView::String(expected) = cv.view() {
                        match global_this.write_existing_own_data_property_if(
                            name,
                            &Value::undefined(),
                            |gv| {
                                matches!(gv.view(), crate::ValueView::String(cur) if crate::JsString::ptr_eq(cur, expected))
                            },
                        ) {
                            crate::value::OwnDataPropertyWrite::Written
                            | crate::value::OwnDataPropertyWrite::ReadOnly => {}
                            crate::value::OwnDataPropertyWrite::NeedsSlowPath => {
                                if global_this.own_property(name).is_some_and(|property| {
                                    matches!(property.value.view(), crate::ValueView::String(cur) if crate::JsString::ptr_eq(cur, expected))
                                }) {
                                    global_this.set(name.to_owned(), Value::undefined());
                                }
                            }
                        }
                    }
                });
            }
            let appended = cell.try_assign_in_place(
                is_strict,
                |value| value.is_string(),
                |value| {
                    let Some(string) = value.as_js_string_mut() else {
                        unreachable!("admitted string")
                    };
                    string.append_in_place(suffix);
                    if lexical && discard {
                        Value::undefined()
                    } else {
                        value.clone()
                    }
                },
            )?;
            if let Some(result) = appended {
                if !lexical && let Some(global_this) = global_this {
                    match global_this.write_existing_own_data_property_if(name, &result, |_| true) {
                        crate::value::OwnDataPropertyWrite::Written
                        | crate::value::OwnDataPropertyWrite::ReadOnly => {}
                        crate::value::OwnDataPropertyWrite::NeedsSlowPath => {
                            if global_this.has_own_property(name) {
                                global_this.set(name.to_owned(), result.clone());
                            }
                        }
                    }
                }
                return Ok(if discard { Value::undefined() } else { result });
            }
        } else if let Some(global_this) = global_this
            && let Some(result) = global_this.append_string_property(name, suffix)
        {
            return Ok(if discard { Value::undefined() } else { result });
        }

        self.append_string_literal_global_via_store(name, suffix, is_strict)
    }

    fn append_string_literal_global_via_store(
        &mut self,
        name: &str,
        suffix: &JsString,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        let left = self.load_global(name)?;
        let suffix_val = Value::string(suffix.clone());
        let result = if crate::bytecode::vm_ops::is_non_reentrant_primitive(&left) {
            let mut env = self.context();
            operations::eval_binary(left, BinaryOp::Add, suffix_val, &mut env)?
        } else {
            self.with_context(|env| operations::eval_binary(left, BinaryOp::Add, suffix_val, env))?
        };
        if is_strict {
            self.store_global_strict(name, result.clone())?;
        } else {
            self.store_global_sloppy(name, result.clone())?;
        }
        Ok(result)
    }
}

pub(in crate::bytecode) fn push_primitive(out: &mut JsStringBuilder, value: &Value) -> bool {
    match value.view() {
        crate::ValueView::String(value) => out.push_js_string(value),
        crate::ValueView::Number(number) => crate::number::push_number_to_builder(out, number),
        crate::ValueView::BigInt(value) => out.push_str(&value.to_string()),
        crate::ValueView::Boolean(true) => out.push_str("true"),
        crate::ValueView::Boolean(false) => out.push_str("false"),
        crate::ValueView::Null => out.push_str("null"),
        crate::ValueView::Undefined => out.push_str("undefined"),
        _ => return false,
    }
    true
}

pub(in crate::bytecode) fn is_appendable(value: &Value) -> bool {
    is_plain_primitive(value)
}

fn is_plain_primitive(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::String(_)
            | crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined
    )
}

fn append_primitive_in_place(left: &mut JsString, right: &Value) {
    match right.view() {
        crate::ValueView::String(right) => left.append_in_place(right),
        crate::ValueView::Number(number) => crate::number::append_number_in_place(left, number),
        crate::ValueView::BigInt(value) => left.append_str_in_place(&value.to_string()),
        crate::ValueView::Boolean(true) => left.append_str_in_place("true"),
        crate::ValueView::Boolean(false) => left.append_str_in_place("false"),
        crate::ValueView::Null => left.append_str_in_place("null"),
        crate::ValueView::Undefined => left.append_str_in_place("undefined"),
        _ => unreachable!("plain primitive checked"),
    }
}

pub(crate) fn concat_primitives(left: Value, right: Value) -> Result<Value, (Value, Value)> {
    if !(left.is_string() || right.is_string())
        || !is_plain_primitive(&left)
        || !is_plain_primitive(&right)
    {
        return Err((left, right));
    }
    let right_len = match (right).view() {
        crate::ValueView::String(right) => right.len_units(),
        _ => 16,
    };
    let mut out = match left.into_owned() {
        crate::ValueOwned::String(mut left) if left.is_unique() => {
            append_primitive_in_place(&mut left, &right);
            return Ok(Value::string(left));
        }
        crate::ValueOwned::String(left) => {
            let mut builder = JsStringBuilder::with_capacity(left.len_units() + right_len);
            builder.push_js_string(&left);
            builder
        }
        left => {
            let left = left.into_value();
            let mut builder = JsStringBuilder::with_capacity(16 + right_len);
            push_primitive(&mut builder, &left);
            builder
        }
    };
    push_primitive(&mut out, &right);
    Ok(Value::string(out.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::compiler;
    use crate::bytecode::reg_code::encode_binary_op;
    use crate::{Value, eval};

    #[test]
    fn primitive_concatenation_extends_an_unshared_left_string() {
        let text = |value: &Value| match value.view() {
            crate::ValueView::String(text) => text.to_utf8_lossy(),
            other => panic!("expected a string, got {other:?}"),
        };
        let left = crate::JsString::from("ab".to_owned());
        let before = left.clone();
        let shared = concat_primitives(Value::string(left), Value::number(1.5)).unwrap();
        assert_eq!(text(&shared), "ab1.5");
        assert!(before.eq_str("ab"));
        let Some(unique) = shared.into_string() else {
            unreachable!()
        };
        let grown = concat_primitives(Value::string(unique), Value::boolean(true)).unwrap();
        assert_eq!(text(&grown), "ab1.5true");
        let appended = concat_primitives(grown, Value::null()).unwrap();
        assert_eq!(text(&appended), "ab1.5truenull");
        for (left, right, expected) in [
            (
                Value::number(2.0),
                Value::string("x".to_owned().into()),
                "2x",
            ),
            (
                Value::undefined(),
                Value::string("!".to_owned().into()),
                "undefined!",
            ),
            (
                Value::string("s".to_owned().into()),
                Value::undefined(),
                "sundefined",
            ),
        ] {
            assert_eq!(text(&concat_primitives(left, right).unwrap()), expected);
        }
        assert!(concat_primitives(Value::number(1.0), Value::number(2.0)).is_err());
        let object = eval("({ toString() { return 'o'; } })").unwrap();
        assert!(concat_primitives(Value::string("a".to_owned().into()), object).is_err());
        assert_eq!(
            eval("var o = { toString() { return 'o'; } }; var s = 'a' + 1; s + o + s;"),
            Ok(Value::string("a1oa1".to_owned().into()))
        );
    }

    #[test]
    fn captured_global_string_append_releases_realm_read_before_sync() {
        assert_eq!(
            eval(
                "var trace = ''; function outer() { return function() { trace += '1'; }; } outer()(); trace;"
            ),
            Ok(Value::string("1".to_owned().into()))
        );
    }

    #[test]
    fn discarded_dynamic_string_append_keeps_direct_store_shape() {
        let script = qjs_parser::parse_script(
            "function join(parts) { let result = ''; for (let index = 0; index < parts.length; index++) { result += parts[index]; } return result; }",
        )
        .expect("script should parse");
        let bytecode = compiler::compile_script(&script).expect("script should compile");
        let join = bytecode
            .reg_code
            .functions
            .iter()
            .find_map(|f| {
                f.name
                    .as_ref()
                    .is_some_and(|name| name.eq_str("join"))
                    .then_some(&f.bytecode)
            })
            .expect("join bytecode should be present");

        let add_flag = encode_binary_op(BinaryOp::Add);
        assert!(
            join.reg_code.insts.iter().any(|inst| {
                inst.op == RegOp::Add
                    && ((inst.flags & !crate::bytecode::reg_code::FLAG_SPEC_BIN_STATIC)
                        & crate::bytecode::reg_code::FLAG_BIN_OP_MASK)
                        == add_flag
                    && (inst.flags & crate::bytecode::reg_code::FLAG_BIN_ASSIGN_DST) != 0
            }) || join.reg_code.insts.windows(2).any(|insts| {
                insts[0].op == RegOp::Add
                    && ((insts[0].flags & !crate::bytecode::reg_code::FLAG_SPEC_BIN_STATIC)
                        & crate::bytecode::reg_code::FLAG_BIN_OP_MASK)
                        == add_flag
                    && insts[1].op == RegOp::AssignLocal
            }),
            "discarded compound assignment should store directly: {:#?}",
            join.reg_code.insts
        );
    }

    #[test]
    fn conditional_string_append_in_function_loop_stays_unique() {
        let script = qjs_parser::parse_script(
            "function build(n) { var text = ''; for (var i = 0; i < n; i++) { if (i >= 0) text += 'a'; } return text; }",
        )
        .expect("script should parse");
        let bytecode = compiler::compile_script(&script).expect("script should compile");
        let build = &bytecode
            .reg_code
            .functions
            .first()
            .expect("build bytecode should be present")
            .bytecode;
        assert!(
            build.locals.iter().all(|local| !local.compiler_temporary),
            "a function body allocates no completion temporaries: {:#?}",
            build.locals
        );
        assert_eq!(
            eval(
                "function build(n) { var text = ''; for (var i = 0; i < n; i++) { if (i % 2) text += 'b'; else text += 'a'; } return text; } build(6);"
            ),
            Ok(Value::string("ababab".into()))
        );
        assert_eq!(
            eval(
                "function build(n) { var text = '', seen; for (var i = 0; i < n; i++) { if (i >= 0) seen = text += 'a'; } return seen + ':' + text; } build(3);"
            ),
            Ok(Value::string("aaa:aaa".into()))
        );
        assert_eq!(
            eval(
                "function build(n) { var text = '', first; for (var i = 0; i < n; i++) { if (i == 0) first = text; if (i >= 0) text += 'a'; } return first + ':' + text; } build(3);"
            ),
            Ok(Value::string(":aaa".into()))
        );
    }

    #[test]
    fn discarded_dynamic_string_append_preserves_alias_and_capture() {
        assert_eq!(
            eval(
                "function collect(parts) {\
                    let result = '';\
                    const initial = result;\
                    function read() { return result; }\
                    for (let index = 0; index < parts.length; index++) {\
                        result += parts[index];\
                    }\
                    return initial + ':' + read() + ':' + result;\
                }\
                collect(['a', 'bc', 'd']);",
            ),
            Ok(Value::string(":abcd:abcd".into()))
        );
    }

    #[test]
    fn compound_string_append_across_binding_boundary_reuses_unique_buffer_and_protects_aliases() {
        let runtime = crate::Runtime::new();
        let realm = runtime.main_realm();
        realm
            .eval("var out = ''; function add(s) { out += '\\n' + s; } add('0');")
            .expect("setup and first append");
        let addr_after_1 = match realm.eval("out;").expect("read out").into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        realm
            .eval("for (var i = 1; i < 5000; i++) { add('' + i); }")
            .expect("5000 global var appends");
        let (addr_after_5000, len_5000) = match realm.eval("out;").expect("read out").into_owned() {
            crate::ValueOwned::String(s) => (s.allocation_addr(), s.len_units()),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        assert_eq!(
            addr_after_1, addr_after_5000,
            "unique global var string should extend in place across BindingBoundary"
        );
        let expected_len: usize = (0..5000).map(|i| 1 + i.to_string().len()).sum();
        assert_eq!(len_5000, expected_len);

        // Creating a JS-visible alias must force copy-on-write and leave `alias` unchanged.
        realm
            .eval("var alias = out; add('tail');")
            .expect("append with live alias");
        let addr_after_alias = match realm.eval("out;").expect("read out").into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        assert_ne!(
            addr_after_alias, addr_after_5000,
            "live JS alias must force a fresh allocation"
        );
        assert_eq!(
            realm.eval("alias.length + ':' + out.length + ':' + out.slice(-5);"),
            Ok(Value::string(
                format!("{expected_len}:{}:\ntail", expected_len + 5).into()
            ))
        );

        // Also verify captured upvalue and local targets across 5,000 calls with numbers/strings.
        let captured_rt = crate::Runtime::new();
        let cap_realm = captured_rt.main_realm();
        cap_realm
            .eval(
                "function makeAcc() {\
                    let buf = '';\
                    return {\
                        add(s) { buf += '\\n' + s; },\
                        read() { return buf; }\
                    };\
                }\
                const acc = makeAcc();\
                acc.add(0);",
            )
            .expect("captured setup");
        let cap_addr_1 = match (cap_realm.eval("acc.read();").unwrap()).into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        cap_realm
            .eval("for (let i = 1; i < 5000; i++) { acc.add(i); }")
            .expect("captured 5000 appends");
        let (cap_addr_5000, cap_len) = match (cap_realm.eval("acc.read();").unwrap()).into_owned() {
            crate::ValueOwned::String(s) => (s.allocation_addr(), s.len_units()),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        assert_eq!(
            cap_addr_1, cap_addr_5000,
            "captured upvalue string should extend in place across 5,000 calls"
        );
        assert_eq!(cap_len, expected_len);

        assert_eq!(
            eval(
                "function localBuild() {\
                    let out = '';\
                    let snap = '';\
                    for (let i = 0; i < 5000; i++) {\
                        if (i === 3) snap = out;\
                        out += '\\n' + i;\
                    }\
                    return snap + '|' + out.length;\
                }\
                localBuild();",
            ),
            Ok(Value::string(format!("\n0\n1\n2|{expected_len}").into()))
        );
    }

    #[test]
    fn fused_binary_locals_and_local_const_string_append_reuse_unique_buffer_and_protect_aliases() {
        let rt = crate::Runtime::new();
        let realm = rt.main_realm();
        let crate::ValueOwned::Array(addrs) = (realm
            .eval(
                "function probeFusedLocal() {\
                    let s = 'prefix_' + 0;\
                    let part = 'p';\
                    let alias = '';\
                    let beforeAlias = '';\
                    for (let i = 0; i < 2000; i++) {\
                        if (i === 1000) { alias = s; }\
                        s += part;\
                        s = s + 'q';\
                        if (i === 999) { beforeAlias = s; }\
                    }\
                    let selfAppend = 'aa';\
                    selfAppend += selfAppend;\
                    return [beforeAlias === alias, alias.length, s.length, selfAppend];\
                }\
                probeFusedLocal();",
            )
            .unwrap())
        .into_owned() else {
            panic!("expected array");
        };
        let items = addrs.to_vec();
        assert_eq!(items[0], Value::boolean(true));
        assert_eq!(items[1], Value::number((8 + 1000 * 2) as f64));
        assert_eq!(items[2], Value::number((8 + 2000 * 2) as f64));
        assert_eq!(items[3], Value::string("aaaa".into()));

        // Verify allocation_addr stays identical across 2,000 fused `buf += part` upvalue appends
        realm
            .eval(
                "function makeFusedAcc() {\
                    let buf = 'init_' + 1;\
                    return {\
                        appendVar(p) { buf += p; },\
                        read() { return buf; }\
                    };\
                }\
                const fusedAcc = makeFusedAcc();\
                fusedAcc.appendVar('a');",
            )
            .unwrap();
        let addr_1 = match (realm.eval("fusedAcc.read();").unwrap()).into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        realm
            .eval("for (let i = 0; i < 2000; i++) { fusedAcc.appendVar('b'); }")
            .unwrap();
        let addr_2000 = match (realm.eval("fusedAcc.read();").unwrap()).into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => {
                let other = other.into_value();
                panic!("expected string, got {other:?}")
            }
        };
        assert_eq!(
            addr_1, addr_2000,
            "fused BinaryLocals `buf += p` must extend unique JsString in place"
        );
    }

    #[test]
    fn top_level_var_let_and_implicit_global_string_appends_reuse_buffer_and_protect_aliases() {
        // 1. Top-level `var` literal & dynamic appends must reuse unique buffers,
        //    keep `globalThis` synchronized, and copy on alias.
        let rt = crate::Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                "var gvLit = 'init_' + 0; gvLit += 'a';\
                 var gvDyn = 'init_' + 1; var chunk = 'b'; gvDyn += chunk;\
                 let glLit = 'init_' + 2; glLit += 'c';\
                 let glDyn = 'init_' + 3; let chunkL = 'd'; glDyn += chunkL;\
                 gImp = 'init_' + 4; gImp += 'e';",
            )
            .unwrap();
        let addr_of = |expr: &str| match realm.eval(expr).unwrap().into_owned() {
            crate::ValueOwned::String(s) => s.allocation_addr(),
            other => panic!("expected string for {expr}, got {:?}", other.into_value()),
        };
        let gv_lit_1 = addr_of("gvLit");
        let gv_dyn_1 = addr_of("gvDyn");
        let gl_lit_1 = addr_of("glLit");
        let gl_dyn_1 = addr_of("glDyn");
        let g_imp_1 = addr_of("gImp");

        realm
            .eval(
                "for (var i = 0; i < 2000; i++) {\
                     gvLit += 'a';\
                     gvDyn += chunk;\
                     glLit += 'c';\
                     glDyn += chunkL;\
                     gImp += 'e';\
                 }",
            )
            .unwrap();

        assert_eq!(
            gv_lit_1,
            addr_of("gvLit"),
            "top-level var literal append must reuse buffer"
        );
        assert_eq!(
            gv_dyn_1,
            addr_of("gvDyn"),
            "top-level var dynamic append must reuse buffer"
        );
        assert_eq!(
            gl_lit_1,
            addr_of("glLit"),
            "top-level let literal append must reuse buffer"
        );
        assert_eq!(
            gl_dyn_1,
            addr_of("glDyn"),
            "top-level let dynamic append must reuse buffer"
        );
        assert_eq!(
            g_imp_1,
            addr_of("gImp"),
            "implicit global literal append must reuse buffer"
        );
        assert_eq!(
            realm
                .eval("globalThis.gvLit.length === 2007 && globalThis.gvDyn.length === 2007 && glLit.length === 2007 && glDyn.length === 2007 && globalThis.gImp.length === 2007")
                .unwrap(),
            Value::boolean(true)
        );

        // 2. Aliasing a top-level string before further appends must preserve the snapshot.
        assert_eq!(
            realm
                .eval(
                    "var av = 'x'; var avSnap = av; av += 'y';\
                     let al = 'm'; let alSnap = al; al += 'n';\
                     avSnap === 'x' && av === 'xy' && globalThis.av === 'xy' && alSnap === 'm' && al === 'mn';"
                )
                .unwrap(),
            Value::boolean(true)
        );

        // 3. Appending to a top-level `const` must still throw TypeError.
        assert!(
            realm.eval("const cStr = 'hi'; cStr += '!';").is_err(),
            "top-level const string append must throw TypeError"
        );

        // 4. Single-statement top-level loop (where the append IS the script's
        //    observable completion value) must both return the completion string
        //    and reuse the unique buffer across iterations.
        realm
            .eval("var singleLoop = 'seed_' + 0; singleLoop += 'x';")
            .unwrap();
        let single_addr_1 = addr_of("singleLoop");
        let completion_val = realm
            .eval("for (var i = 0; i < 2000; i++) { singleLoop += 'x'; }")
            .unwrap();
        let single_addr_2 = match completion_val.into_owned() {
            crate::ValueOwned::String(s) => {
                assert_eq!(s.len_units(), 2007);
                s.allocation_addr()
            }
            other => panic!("expected completion string, got {:?}", other.into_value()),
        };
        assert_eq!(
            single_addr_1, single_addr_2,
            "top-level loop whose append is the completion value must still reuse unique buffer"
        );
    }
}
