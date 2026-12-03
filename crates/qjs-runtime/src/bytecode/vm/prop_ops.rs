//! Computed, named, and indexed property slow-path helpers for `Vm`.

use super::{
    NO_REG, NamedPropertyCache, ObjectRef, OwnDataPropertyWrite, PropertyKey, RuntimeError, Value,
    Vm, array_index_from_number, get_property, get_property_key, set_property_key,
};

impl Vm<'_, '_> {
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
            let key_name = match &key_value {
                Value::String(key) => Some(key.to_string()),
                Value::Number(number) => Some(number.to_string()),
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
        if let Value::Number(number) = &key_value
            && let Some(index) = array_index_from_number(*number)
            && index < crate::value::MAX_DENSE_STORAGE_LENGTH
        {
            if let Value::Array(elements) = &object
                && let Some(value) = elements.direct_dense_index_value(index)
            {
                return Ok(value);
            }
            if let Value::Object(object) = &object
                && crate::typed_array::is_typed_array_object(object)
            {
                return Ok(crate::typed_array::integer_indexed_value(object, index));
            }
            if let Value::String(text) = &object
                && let Some(code_unit) = text.unit_at(index)
            {
                return Ok(Value::String(crate::JsString::from_code_unit(code_unit)));
            }
        }
        if let Value::String(name) = &key_value {
            if let Value::Object(receiver) = &object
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
        let key = self.coerce_property_key(key_value)?;
        let value = if let Some(value) = self.try_direct_get(&object, &key) {
            value
        } else if let PropertyKey::String(key) = &key
            && let Some(result) = self.try_direct_leaf_getter(&object, key)
        {
            result?
        } else {
            let mut env = self.context();
            get_property_key(object, &key, &mut env)?
        };
        Ok(value)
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
            let direct_eval_lookup =
                self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot);
            if self.slot_is_authoritative(slot) && !direct_eval_lookup {
                let cached = if slot < self.num_locals() && self.is_local_initialized(slot) {
                    let object = self.regs()[slot].clone();
                    if let Some(value) = object.unconditional_named_js_hook(key) {
                        Some(value)
                    } else if let Value::Object(receiver) = &object
                        && receiver.is_typed_array_exotic()
                        && key.eq_str("length")
                    {
                        Self::cached_typed_array_length(&object, receiver, cache)
                    } else {
                        let context = self.context();
                        cache
                            .get_value(&object, Some(&context))
                            .or_else(|| cache.read_value(&object, name, Some(&context)))
                    }
                } else {
                    None
                };
                if let Some(value) = cached {
                    return Ok(value);
                }
            }
            self.load_local(slot)?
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
        if matches!(object, Value::Null | Value::Undefined) {
            let object_name = if matches!(object, Value::Null) {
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
        let value = if let Some(value) = self.try_cached_get_named(&object, name, cache) {
            value
        } else if let Some(property) = cache.accessor(&object) {
            let mut env = self.context();
            crate::property::property_descriptor_value(Some(property), object, &mut env)?
        } else if let Some(result) = self.try_direct_leaf_getter(&object, key) {
            result?
        } else {
            let mut env = self.context();
            get_property(object, key, &mut env)?
        };
        Ok(value)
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
            let direct_eval_lookup =
                self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot);
            if self.slot_is_authoritative(slot)
                && !direct_eval_lookup
                && let Some(object) = self.get_local(slot)
            {
                let value = match object {
                    Value::Array(elements) => elements.direct_dense_index_value(index),
                    Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                        Some(crate::typed_array::integer_indexed_value(object, index))
                    }
                    Value::String(text) => text
                        .unit_at(index)
                        .map(|u| Value::String(crate::JsString::from_code_unit(u))),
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
        if matches!(object, Value::Null | Value::Undefined) {
            let object_name = if matches!(object, Value::Null) {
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
        if let Value::Array(elements) = &object
            && let Some(value) = elements.direct_dense_index_value(index)
        {
            return Ok(value);
        }
        if let Value::Object(object) = &object
            && crate::typed_array::is_typed_array_object(object)
        {
            return Ok(crate::typed_array::integer_indexed_value(object, index));
        }
        if let Value::String(text) = &object
            && let Some(code_unit) = text.unit_at(index)
        {
            return Ok(Value::String(crate::JsString::from_code_unit(code_unit)));
        }

        let key = PropertyKey::String(crate::JsString::from(index.to_string()));
        let value = if let Some(value) = self.try_direct_get(&object, &key) {
            value
        } else {
            let mut env = self.context();
            get_property_key(object, &key, &mut env)?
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
        let array_index = match &key_value {
            Value::Number(number) => array_index_from_number(*number),
            Value::String(key) => crate::value::array_index_property_key_js(key),
            _ => None,
        };
        if let Some(index) = array_index
            && let Value::Array(elements) = &object
            && elements.try_overwrite_dense_index(index, &value)
        {
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Some(index) = array_index
            && let Value::Array(elements) = &object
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
        if let Value::Number(number) = &key_value
            && let Some(index) = array_index_from_number(*number)
            && let Value::Object(typed_array) = &object
            && crate::typed_array::is_typed_array_object(typed_array)
        {
            self.set_typed_array_index(typed_array, index, &value, is_strict)?;
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Value::String(name) = &key_value
            && let Value::Object(target) = &object
            && !self.is_global_object(&object)
            && let Some(lease) = name.property_key_lease(self.realm().atoms())
        {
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
        let key = self.coerce_property_key(key_value)?;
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

        if let Value::Array(elements) = &object
            && elements.try_overwrite_dense_index(index, &value)
        {
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }
        if let Value::Array(elements) = &object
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

        if let Value::Object(typed_array) = &object
            && crate::typed_array::is_typed_array_object(typed_array)
        {
            self.set_typed_array_index(typed_array, index, &value, is_strict)?;
            if !discard {
                self.write_reg(dst, value);
            }
            return Ok(());
        }

        let written = self.set_property_value(
            object,
            PropertyKey::String(crate::JsString::from(index.to_string())),
            value,
            is_strict,
        )?;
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
            None => {
                let mut env = self.context();
                crate::typed_array::set_integer_indexed_element(
                    object,
                    index,
                    value.clone(),
                    &mut env,
                )?
            }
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
            && let (Value::Object(object), PropertyKey::String(key)) = (&object, &key)
        {
            let domain = self.realm().atoms();
            let lease = domain
                .find_js_string(key)
                .unwrap_or_else(|| domain.intern_js_string(key));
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
        let mut env = self.context();
        let wrote_data = set_property_key(object, key.clone(), value.clone(), &mut env)?;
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
