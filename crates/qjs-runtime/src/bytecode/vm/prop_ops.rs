//! Computed, named, and indexed property slow-path helpers for `Vm`.

use super::{
    NO_REG, NamedPropertyCache, ObjectRef, OwnDataPropertyWrite, PropertyKey, RuntimeError, Value,
    Vm, array_index_from_number, get_property, get_property_key, set_property_key,
};

impl Vm<'_, '_> {
    #[inline]
    fn coerce_property_key_cached(&mut self, value: Value) -> Result<PropertyKey, RuntimeError> {
        if let Some(number) = value.as_number() {
            let idx = number as u32;
            if idx < u32::MAX && f64::from(idx) == number {
                return Ok(PropertyKey::Index(idx));
            }
            let signed = number as i32;
            if f64::from(signed) == number
                && let Some(text) = self.realm().atoms().small_int_string(signed)
            {
                return Ok(PropertyKey::String(text));
            }
        }
        self.coerce_property_key(value)
    }

    /// Fast read of `arguments.length` on a `LAZY_ARGUMENTS` frame without
    /// materializing the `Arguments` object.
    #[cold]
    #[inline(never)]
    pub(super) fn try_read_lazy_arguments_length(&self, local_slot: usize) -> Option<Value> {
        debug_assert_ne!(
            self.top_header().flags & super::super::frame_bank::LAZY_ARGUMENTS,
            0
        );
        let bc = self.current_bytecode();
        if bc.binding_plan.arguments_slot != Some(local_slot) {
            return None;
        }
        let num_regs = usize::from(bc.reg_code.num_registers);
        let argc = usize::from(self.top_header().width).saturating_sub(num_regs);
        Some(Value::number(argc as f64))
    }

    /// Cold helper for `arguments.length` on `LAZY_ARGUMENTS` frames, gated by
    /// the caller's single flag check so ordinary `.length`/named property reads
    /// never execute `JsString::eq_str("length")`.
    #[cold]
    #[inline(never)]
    fn try_read_lazy_arguments_named_cold(
        &self,
        local_slot: usize,
        key: &crate::JsString,
    ) -> Option<Value> {
        if key.eq_str("length") {
            self.try_read_lazy_arguments_length(local_slot)
        } else {
            None
        }
    }

    /// Fast read of `arguments[index]` (`index < argc`) on a `LAZY_ARGUMENTS`
    /// frame without materializing the `Arguments` object.
    ///
    /// Out-of-bounds indices (`index >= argc`) return `None` so the caller
    /// materializes `arguments` and preserves `Object.prototype` lookup.
    #[cold]
    #[inline(never)]
    pub(super) fn try_read_lazy_arguments_index(
        &self,
        local_slot: usize,
        index: usize,
    ) -> Option<Value> {
        debug_assert_ne!(
            self.top_header().flags & super::super::frame_bank::LAZY_ARGUMENTS,
            0
        );
        let bc = self.current_bytecode();
        if bc.binding_plan.arguments_slot != Some(local_slot) {
            return None;
        }
        let num_regs = usize::from(bc.reg_code.num_registers);
        let argc = usize::from(self.top_header().width).saturating_sub(num_regs);
        if index >= argc {
            return None;
        }
        let regs = self.regs();
        if !self.is_strict()
            && let Some(pslot) = bc.mapped_argument_slot(index)
        {
            Some(crate::bytecode::vm_bindings::clone_local_value(
                &regs[pslot],
            ))
        } else {
            Some(crate::bytecode::vm_bindings::clone_local_value(
                &regs[num_regs + index],
            ))
        }
    }

    pub(super) fn get_prop_values(
        &mut self,
        object: Value,
        key_value: Value,
    ) -> Result<Value, RuntimeError> {
        if object.is_nullish() {
            let object_name = if object.is_null() {
                "null"
            } else {
                "undefined"
            };
            let key_name = match (key_value).view() {
                crate::ValueView::String(key) => Some(key.to_string()),
                crate::ValueView::Number(number) => Some(number.to_string()),
                _ => None,
            };
            let message = match key_name {
                Some(key) => {
                    format!("TypeError: Cannot read properties of {object_name} (reading '{key}')")
                }
                None => format!("TypeError: cannot convert {object_name} to object"),
            };
            return Err(RuntimeError {
                thrown: None,
                message,
            });
        }
        if let Some(number) = (key_value).as_number()
            && let Some(index) = array_index_from_number(number)
            && index < crate::value::MAX_DENSE_STORAGE_LENGTH
        {
            if let Some(elements) = (object).as_array() {
                if let Some(value) = elements.direct_dense_index_value(index) {
                    return Ok(value);
                }
                if !elements.has_index(index)
                    && !elements.has_property_at_index(index)
                    && self.array_uses_realm_prototype(elements)
                    && !self
                        .array_prototype_chain_has_index_hazard()
                        .unwrap_or(true)
                {
                    return Ok(Value::undefined());
                }
            }
            if let Some(object) = (object).as_object()
                && crate::typed_array::is_typed_array_object(object)
            {
                return Ok(crate::typed_array::integer_indexed_value(object, index));
            }
            if let Some(text) = (object).as_js_string()
                && let Some(code_unit) = text.unit_at(index)
            {
                return Ok(Value::string(crate::JsString::from_code_unit(code_unit)));
            }
        }
        if let Some(name) = (key_value).as_js_string() {
            if let Some(receiver) = (object).as_object()
                && !crate::symbol::is_symbol_primitive(receiver)
                && let crate::value::OwnDataPropertyRead::Data(value) =
                    receiver.own_data_property_read_string(name)
            {
                return Ok(value);
            }
            if let Some(value) = self.try_direct_get_string(&object, name) {
                return Ok(value);
            }
        }
        let key = self.coerce_property_key_cached(key_value)?;
        let value = if let Some(value) = self.try_direct_get(&object, &key) {
            value
        } else if let PropertyKey::String(key) = &key
            && let Some(result) = self.try_direct_leaf_getter(&object, key)
        {
            result?
        } else {
            self.with_context(|env| get_property_key(object, &key, env))?
        };
        Ok(value)
    }

    fn invoke_cached_accessor(
        &mut self,
        property: crate::Property,
        receiver: Value,
    ) -> Result<Value, RuntimeError> {
        let Some((getter, _)) = property.into_accessor_parts() else {
            return Ok(Value::undefined());
        };
        let Some(getter) = getter else {
            return Ok(Value::undefined());
        };
        if let Some(func) = getter.as_function()
            && func.native_entry.is_none()
            && let Some(plan) =
                super::super::vm_call_fast::frame_call_plan_if_admitted_for_argc(func, 0)
        {
            self.runtime
                .stack_policy
                .check_call_entry_in_realm(self.realm())?;
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            return super::eval_shared_stack_direct_leaf(
                getter,
                receiver,
                None,
                &[],
                self.runtime,
                plan,
                false,
            );
        }
        self.with_context(|env| {
            crate::function::call_function(getter, receiver, Vec::new(), env, false)
        })
    }

    pub(super) fn get_named_prop_value(
        &mut self,
        obj_reg: u16,
        local_slot_reg: u16,
        name: &crate::property::atom::Atom,
        cache: &NamedPropertyCache,
    ) -> Result<Value, RuntimeError> {
        let key = name.js_string();
        let object = if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if (self.top_header().flags & super::super::frame_bank::LAZY_ARGUMENTS) != 0
                && let Some(value) = self.try_read_lazy_arguments_named_cold(slot, key)
            {
                return Ok(value);
            }
            let direct_eval_lookup =
                self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot);
            if self.slot_is_authoritative(slot)
                && !direct_eval_lookup
                && slot < self.num_locals()
                && self.is_local_initialized(slot)
            {
                crate::bytecode::vm_bindings::clone_local_value(&self.regs()[slot])
            } else {
                self.load_local(slot)?
            }
        } else {
            self.take_reg(obj_reg)
        };
        self.get_named_prop_of_value_result(object, name, cache)
    }

    pub(in crate::bytecode) fn get_named_prop_of_value_result(
        &mut self,
        object: Value,
        name: &crate::property::atom::Atom,
        cache: &NamedPropertyCache,
    ) -> Result<Value, RuntimeError> {
        let key = name.js_string();
        if object.is_nullish() {
            let object_name = if object.is_null() {
                "null"
            } else {
                "undefined"
            };
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "TypeError: Cannot read properties of {object_name} (reading '{key}')"
                ),
            });
        }
        if let Some(value) = object.unconditional_named_js_hook(key) {
            return Ok(value);
        }
        if let Some(receiver) = object.as_object()
            && receiver.is_typed_array_exotic()
            && key.eq_str("length")
            && let Some(value) = Self::cached_typed_array_length(&object, receiver, cache)
        {
            return Ok(value);
        }
        if let Some(value) = cache.get_value(&object, None) {
            return Ok(value);
        }
        if let Some(property) = cache.hot_mono_accessor(&object) {
            return self.invoke_cached_accessor(property, object);
        }
        if let Some(outcome) = self.cached_get_named_miss_outcome(&object, name, cache) {
            return match outcome {
                super::super::named_property_cache::ReadOutcome::Value(value) => Ok(value),
                super::super::named_property_cache::ReadOutcome::Accessor(property) => {
                    self.invoke_cached_accessor(property, object)
                }
            };
        }
        if let Some(result) = self.try_direct_leaf_getter(&object, key) {
            return result;
        }
        self.with_context(|env| get_property(object, key, env))
    }

    pub(in crate::bytecode) fn get_named_prop_of_value(
        &mut self,
        dst: u16,
        object: Value,
        name: &crate::property::atom::Atom,
        cache: &NamedPropertyCache,
    ) -> Result<(), RuntimeError> {
        let value = self.get_named_prop_of_value_result(object, name, cache)?;
        self.write_reg(dst, value);
        Ok(())
    }

    pub(super) fn get_index_prop_value(
        &mut self,
        obj_reg: u16,
        local_slot_reg: u16,
        index: usize,
    ) -> Result<Value, RuntimeError> {
        let object = if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if (self.top_header().flags & super::super::frame_bank::LAZY_ARGUMENTS) != 0
                && let Some(value) = self.try_read_lazy_arguments_index(slot, index)
            {
                return Ok(value);
            }
            let direct_eval_lookup =
                self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot);
            if self.slot_is_authoritative(slot)
                && !direct_eval_lookup
                && let Some(object) = self.get_local(slot)
            {
                let value = match object.view() {
                    crate::ValueView::Array(elements) => elements.direct_dense_index_value(index),
                    crate::ValueView::Object(object)
                        if crate::typed_array::is_typed_array_object(object) =>
                    {
                        Some(crate::typed_array::integer_indexed_value(object, index))
                    }
                    crate::ValueView::String(text) => text
                        .unit_at(index)
                        .map(|u| Value::string(crate::JsString::from_code_unit(u))),
                    _ => None,
                };
                if let Some(value) = value {
                    return Ok(value);
                }
            }
            self.load_local(slot)?
        } else {
            self.take_reg(obj_reg)
        };
        if object.is_nullish() {
            let object_name = if object.is_null() {
                "null"
            } else {
                "undefined"
            };
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "TypeError: Cannot read properties of {object_name} (reading '{index}')"
                ),
            });
        }
        if let Some(elements) = (object).as_array()
            && let Some(value) = elements.direct_dense_index_value(index)
        {
            return Ok(value);
        }
        if let Some(object) = (object).as_object()
            && crate::typed_array::is_typed_array_object(object)
        {
            return Ok(crate::typed_array::integer_indexed_value(object, index));
        }
        if let Some(text) = (object).as_js_string()
            && let Some(code_unit) = text.unit_at(index)
        {
            return Ok(Value::string(crate::JsString::from_code_unit(code_unit)));
        }

        let key = PropertyKey::from_index(index);
        let value = if let Some(value) = self.try_direct_get(&object, &key) {
            value
        } else {
            self.with_context(|env| get_property_key(object, &key, env))?
        };
        Ok(value)
    }

    pub(super) fn set_prop_values(
        &mut self,
        dst: u16,
        object: Value,
        key_value: Value,
        value: Value,
        is_strict: bool,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let array_index = match (key_value).view() {
            crate::ValueView::Number(number) => array_index_from_number(number),
            crate::ValueView::String(key) => crate::value::array_index_property_key_js(key),
            _ => None,
        };
        if let Some(index) = array_index
            && let Some(elements) = (object).as_array()
            && elements.try_overwrite_dense_index(index, &value)
        {
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Some(index) = array_index
            && let Some(elements) = (object).as_array()
            && elements.dense_index_store_eligible(index)
            && self.array_uses_realm_prototype(elements)
            && !self
                .array_prototype_chain_has_index_hazard()
                .unwrap_or(true)
        {
            if discard {
                let wrote = elements.set(index, value);
                debug_assert!(wrote);
            } else {
                let wrote = elements.set(index, value.clone());
                debug_assert!(wrote);
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Some(number) = (key_value).as_number()
            && let Some(index) = array_index_from_number(number)
            && let Some(typed_array) = (object).as_object()
            && crate::typed_array::is_typed_array_object(typed_array)
        {
            self.set_typed_array_index(typed_array, index, &value, is_strict)?;
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Some(name) = (key_value).as_js_string()
            && let Some(target) = (object).as_object()
            && !self.is_global_object(&object)
        {
            match target.write_existing_own_data_property_js(name, &value) {
                OwnDataPropertyWrite::Written => {
                    if !discard {
                        self.write_reg(dst, value);
                    }
                    return Ok(());
                }
                OwnDataPropertyWrite::ReadOnly => {
                    if is_strict {
                        return Err(RuntimeError {
                            thrown: None,
                            message: "TypeError: cannot set property".to_owned(),
                        });
                    }
                    if !discard {
                        self.write_reg(dst, value);
                    }
                    return Ok(());
                }
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
            if let Some(lease) = name.property_key_lease(self.realm().atoms()) {
                match target
                    .write_or_create_computed_data_key(&lease, &value)
                    .result
                {
                    OwnDataPropertyWrite::Written => {
                        if !discard {
                            self.write_reg(dst, value);
                        }
                        return Ok(());
                    }
                    OwnDataPropertyWrite::ReadOnly => {
                        if is_strict {
                            return Err(RuntimeError {
                                thrown: None,
                                message: "TypeError: cannot set property".to_owned(),
                            });
                        }
                        if !discard {
                            self.write_reg(dst, value);
                        }
                        return Ok(());
                    }
                    OwnDataPropertyWrite::NeedsSlowPath => {}
                }
            }
        }
        let key = self.coerce_property_key_cached(key_value)?;
        let written = self.set_property_value(object, key, value, is_strict)?;
        if !discard {
            self.write_reg(dst, written);
        }
        Ok(())
    }

    pub(super) fn set_index_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let is_strict = (flags & crate::bytecode::reg_code::FLAG_SET_STRICT) != 0;
        let obj_is_local = (flags & crate::bytecode::reg_code::FLAG_SET_NAMED_OBJ_LOCAL) != 0;
        let obj_is_this = (flags & crate::bytecode::reg_code::FLAG_SET_NAMED_OBJ_THIS) != 0;
        let val_is_local = (flags & crate::bytecode::reg_code::FLAG_SET_NAMED_VAL_LOCAL) != 0;
        let discard = (flags & crate::bytecode::reg_code::FLAG_SET_DISCARD) != 0;
        let temp_val = (!val_is_local).then(|| self.take_reg(val_reg));
        let temp_obj = (!obj_is_local && !obj_is_this).then(|| self.take_reg(obj_reg));
        let object = if obj_is_this {
            self.this_value()?
        } else if obj_is_local {
            self.eval_load_local_op(obj_reg as usize)?
        } else {
            temp_obj.expect("temp obj")
        };
        let value = match temp_val {
            Some(v) => v,
            None => self.eval_load_local_op(val_reg as usize)?,
        };

        if let Some(elements) = (object).as_array()
            && elements.try_overwrite_dense_index(index, &value)
        {
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Some(elements) = (object).as_array()
            && elements.dense_index_store_eligible(index)
            && self.array_uses_realm_prototype(elements)
            && !self
                .array_prototype_chain_has_index_hazard()
                .unwrap_or(true)
        {
            if discard {
                let wrote = elements.set(index, value);
                debug_assert!(wrote);
            } else {
                let wrote = elements.set(index, value.clone());
                debug_assert!(wrote);
                self.write_reg(dst, value);
            }
            return Ok(());
        }

        if let Some(typed_array) = (object).as_object()
            && crate::typed_array::is_typed_array_object(typed_array)
        {
            self.set_typed_array_index(typed_array, index, &value, is_strict)?;
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }

        let written =
            self.set_property_value(object, PropertyKey::from_index(index), value, is_strict)?;
        if !discard {
            self.write_reg(dst, written);
        }
        Ok(())
    }

    fn set_typed_array_index(
        &mut self,
        object: &ObjectRef,
        index: usize,
        value: &Value,
        is_strict: bool,
    ) -> Result<(), RuntimeError> {
        let written = match crate::typed_array::try_set_integer_indexed_primitive_element(
            object, index, value,
        ) {
            Some(written) => written,
            None => self.with_context(|env| {
                crate::typed_array::set_integer_indexed_element(object, index, value.clone(), env)
            })?,
        };
        if !written && is_strict {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot set property".to_owned(),
            });
        }
        Ok(())
    }

    pub(in crate::bytecode) fn set_property_value(
        &mut self,
        object: Value,
        key: PropertyKey,
        value: Value,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        if self.symbol_primitive_set_fails(&object, &key) {
            if is_strict {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: cannot assign property on Symbol primitive".to_owned(),
                });
            }
            return Ok(value);
        }
        let updates_global_binding = self.is_global_object(&object);
        if !updates_global_binding
            && let (crate::ValueView::Object(object), PropertyKey::String(key)) =
                ((object).view(), &key)
        {
            let domain = self.realm().atoms();
            let lease = key.intern_property_key_lease(domain);
            match object
                .write_or_create_computed_data_key(&lease, &value)
                .result
            {
                OwnDataPropertyWrite::Written => return Ok(value),
                OwnDataPropertyWrite::ReadOnly => {
                    if is_strict {
                        return Err(RuntimeError {
                            thrown: None,
                            message: "TypeError: cannot set property".to_owned(),
                        });
                    }
                    return Ok(value);
                }
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
        }
        let wrote_data =
            self.with_context(|env| set_property_key(object, key.clone(), value.clone(), env))?;
        if !wrote_data && is_strict {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot set property".to_owned(),
            });
        }
        if updates_global_binding
            && wrote_data
            && let crate::PropertyKey::String(key) = key
            && let Ok(utf8_key) = key.to_utf8_strict()
            && !self
                .realm()
                .cell(&utf8_key)
                .is_some_and(|c| c.metadata().kind == crate::binding::BindingKind::Lexical)
        {
            match self.global_this_own_property(&utf8_key) {
                Some(property) if !property.is_accessor() => {
                    self.realm().insert_value(utf8_key, property.value);
                }
                _ => {
                    self.remove_realm(&utf8_key);
                }
            }
        }
        Ok(value)
    }
}
