use super::super::{FrameExit, Vm};
use crate::Bytecode;
use crate::bytecode::ir::{NamedPropertyCache, PropertyNameId};
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_OBJ_LOCAL,
    FLAG_SET_STRICT, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL, NamedGetSite,
};
use crate::{RuntimeError, Value};

impl Vm<'_, '_> {
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
        flags: u8,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| {
                debug_assert_eq!(atom.js_string(), &site.js_key);
                self.get_named_prop_value(obj_reg, local_slot_reg, &atom, &site.cache)
            });
        let Some(read) = self.handle_runtime_result(result)? else {
            return Ok(None);
        };
        self.settle_property_read(dst, read, assign_dst)
    }

    fn finish_named_prop_of_value(
        &mut self,
        code: &Bytecode,
        dst: u16,
        object: Value,
        site: &NamedGetSite,
        assign_dst: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if object.is_string()
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_dst_or_assign(dst, value, assign_dst)?;
            return Ok(None);
        }
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| self.get_named_prop_of_value(object, &atom, &site.cache));
        let Some(read) = self.handle_runtime_result(result)? else {
            return Ok(None);
        };
        self.settle_property_read(dst, read, assign_dst)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_this_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
        flags: u8,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let this_res = self.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(None);
        };
        self.finish_named_prop_of_value(code, dst, object, site, assign_dst)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_this_method_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let this_res = self.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(None);
        };
        let recv_copy = crate::bytecode::vm_bindings::clone_local_value(&object);
        self.write_reg(dst, recv_copy);
        self.finish_named_prop_of_value(code, dst + 1, object, site, false)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_method_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        recv_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let (object, callee_dst) = if local_slot_reg != crate::bytecode::reg_code::NO_REG {
            let load_res = self.eval_load_local_op(local_slot_reg as usize);
            let Some(val) = self.handle_runtime_result(load_res)? else {
                return Ok(None);
            };
            let recv_copy = crate::bytecode::vm_bindings::clone_local_value(&val);
            self.write_reg(dst, recv_copy);
            (val, dst + 1)
        } else {
            (
                crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(recv_reg)),
                dst,
            )
        };
        self.finish_named_prop_of_value(code, callee_dst, object, site, false)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_prop_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        index: usize,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let result = self.get_index_prop_value(obj_reg, local_slot_reg, index);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn try_op_get_elem_lazy_arguments_cold(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        temp_key: Option<&Value>,
        assign_dst: bool,
    ) -> Result<bool, RuntimeError> {
        let lazy_val = {
            let key_ref = temp_key.unwrap_or_else(|| &self.regs()[key_reg as usize]);
            match key_ref.view() {
                crate::ValueView::Number(n) => super::super::array_index_from_number(n)
                    .and_then(|idx| self.try_read_lazy_arguments_index(obj_reg as usize, idx)),
                crate::ValueView::String(s) if s.eq_str("length") => {
                    self.try_read_lazy_arguments_length(obj_reg as usize)
                }
                _ => None,
            }
        };
        let Some(value) = lazy_val else {
            return Ok(false);
        };
        self.write_dst_or_assign(dst, value, assign_dst)?;
        Ok(true)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_get_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        flags: u8,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let obj_is_local = (flags & 0x01) != 0;
        let key_is_local = (flags & 0x02) != 0;
        let assign_dst = (flags & 0x80) != 0;
        let obj_fast_local = obj_is_local
            && obj_reg < 128
            && (self.active.fast_read_locals & (1_u128 << obj_reg)) != 0;
        let key_fast_local = key_is_local
            && key_reg < 128
            && (self.active.fast_read_locals & (1_u128 << key_reg)) != 0;
        let temp_key = (!key_is_local).then(|| self.take_reg(key_reg));
        let temp_obj = (!obj_is_local).then(|| self.take_reg(obj_reg));
        if obj_is_local
            && !obj_fast_local
            && (self.top_header().flags & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0
            && (!key_is_local || key_fast_local)
            && self.try_op_get_elem_lazy_arguments_cold(
                dst,
                obj_reg,
                key_reg,
                temp_key.as_ref(),
                assign_dst,
            )?
        {
            return Ok(None);
        }
        if (!obj_is_local || obj_fast_local) && (!key_is_local || key_fast_local) {
            let direct = {
                let regs = self.regs();
                let obj_ref = temp_obj.as_ref().unwrap_or_else(|| &regs[obj_reg as usize]);
                let key_ref = temp_key.as_ref().unwrap_or_else(|| &regs[key_reg as usize]);
                match (obj_ref.view(), key_ref.view()) {
                    (crate::ValueView::Object(receiver), crate::ValueView::String(name))
                        if !crate::symbol::is_symbol_primitive(receiver)
                            && !receiver.is_typed_array_exotic()
                            && !receiver.is_module_namespace_exotic() =>
                    {
                        match crate::bytecode::vm_props::ordinary_chain_data_value(receiver, name) {
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::Data(value)) => {
                                Some(value)
                            }
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::Missing) => {
                                Some(Value::undefined())
                            }
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::NeedsSlowPath)
                            | Err(_) => None,
                        }
                    }
                    _ => None,
                }
            };
            if let Some(value) = direct {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                return Ok(None);
            }
        }
        let result = (|| {
            let object = match temp_obj {
                Some(v) => v,
                None if obj_fast_local => {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(obj_reg))
                }
                None => self.load_local_and_cache(obj_reg as usize)?,
            };
            let key_value = match temp_key {
                Some(v) => v,
                None if key_fast_local => {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(key_reg))
                }
                None => self.load_local_and_cache(key_reg as usize)?,
            };
            self.get_prop_values(object, key_value)
        })();
        let Some(read) = self.handle_runtime_result(result)? else {
            return Ok(None);
        };
        self.settle_property_read(dst, read, assign_dst)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_set_prop(
        &mut self,
        dst: u16,
        key_or_zero: u16,
        val_reg: u16,
        imm: u32,
        flags: u8,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let is_strict = (flags & FLAG_SET_STRICT) != 0;
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
        let discard = (flags & FLAG_SET_DISCARD) != 0;
        let temp_val = (!val_is_local).then(|| self.take_reg(val_reg));
        let temp_key = (!key_is_local).then(|| self.take_reg(key_or_zero));
        let temp_obj = (!obj_is_local).then(|| self.take_reg(dst));
        let result = (|| {
            let object = match temp_obj {
                Some(v) => v,
                None => self.eval_load_local_op((imm & 0xffff) as usize)?,
            };
            let key_value = match temp_key {
                Some(v) => v,
                None => self.eval_load_local_op((imm >> 16) as usize)?,
            };
            let value = match temp_val {
                Some(v) => v,
                None => self.eval_load_local_op(val_reg as usize)?,
            };
            self.set_prop_values(object, key_value, value, is_strict, discard)
        })();
        let Some(write) = self.handle_runtime_result(result)? else {
            return Ok(None);
        };
        self.settle_property_write(dst, write, discard)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_set_prop_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let result = self.set_index_prop(dst, obj_reg, val_reg, index, flags);
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_set_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        key_str: &str,
        name: PropertyNameId,
        cache: Option<&NamedPropertyCache>,
        flags: u8,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let is_strict = (flags & 0x01) != 0;
        let obj_is_local = (flags & 0x02) != 0;
        let obj_is_this = (flags & 0x04) != 0;
        let val_is_local = (flags & 0x08) != 0;
        let discard = (flags & 0x80) != 0;
        let temp_val = (!val_is_local).then(|| self.take_reg(val_reg));
        let temp_obj = (!obj_is_local && !obj_is_this).then(|| self.take_reg(obj_reg));
        let result = (|| {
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
            let atom = code.linked_property_name(self.realm().atoms(), name)?;
            self.set_named_prop(object, value, key_str, &atom, cache, is_strict)
        })();
        let Some(write) = self.handle_runtime_result(result)? else {
            return Ok(None);
        };
        self.settle_property_write(dst, write, discard)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_to_property_key_for_access(
        &mut self,
        dst: u16,
        src: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let src_is_local = (flags & FLAG_SRC_LOCAL) != 0;
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let value = if src_is_local {
            let load = self.eval_load_local_op(src as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            v
        } else {
            match self.peek_reg(src).view() {
                crate::ValueView::Number(number)
                    if crate::bytecode::vm_props::array_index_from_number(number).is_some() =>
                {
                    if assign_dst || dst != src {
                        let value = self.take_reg(src);
                        self.write_dst_or_assign(dst, value, assign_dst)?;
                    }
                    return Ok(());
                }
                crate::ValueView::String(_) => {
                    if assign_dst || dst != src {
                        let value = self.take_reg(src);
                        self.write_dst_or_assign(dst, value, assign_dst)?;
                    }
                    return Ok(());
                }
                _ => self.take_reg(src),
            }
        };
        if matches!(
            (value).view(),
            crate::ValueView::String(_) | crate::ValueView::Number(_)
        ) {
            if let Some(number) = (value).as_number()
                && crate::bytecode::vm_props::array_index_from_number(number).is_some()
            {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                return Ok(());
            }
            if (value).is_string() {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                return Ok(());
            }
        }
        let result = self.coerce_property_key(value);
        if let Some(key) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, key.into_value(), assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_require_object_coercible(
        &mut self,
        reg: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        if (flags & FLAG_SRC_LOCAL) != 0 {
            let load = self.eval_load_local_op(reg as usize);
            let Some(value) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            if value.is_nullish() {
                let result: Result<(), RuntimeError> = Err(RuntimeError::type_error(
                    "cannot destructure undefined or null",
                ));
                self.handle_runtime_result(result)?;
            }
            return Ok(());
        }
        self.require_object_coercible(reg)
    }
}
