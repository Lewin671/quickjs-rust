//! Callback-free inline named and computed property IC fast paths for
//! [`SegmentFrame`] inside `Vm::dispatch`.

use super::inline_data::SegmentFrame;
use super::*;
use crate::bytecode::frame_bank::store_slot;
use crate::bytecode::reg_code::{NamedGetSite, NamedSetSite};

impl SegmentFrame<'_> {
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_named(
        &mut self,
        dst: u16,
        obj_reg: u16,
        site: &NamedGetSite,
    ) -> bool {
        if obj_reg == NO_REG {
            let Some(slot) = site.cache.local_slot() else {
                return false;
            };
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            if let Some(value) = fast_get_named_from_value(self.realm, &self.regs[slot], site) {
                self.write_reg(dst, value);
                return true;
            }
            return false;
        }
        if let Some(value) = fast_get_named_from_value(self.realm, self.peek_reg(obj_reg), site) {
            if dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_this_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver) = self.initialized_receiver() else {
            return false;
        };
        if let Some(value) = fast_get_named_from_value(self.realm, receiver, site) {
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_this_method_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver) = self.initialized_receiver() else {
            return false;
        };
        if let Some(callee) = fast_get_named_from_value(self.realm, receiver, site) {
            let recv_val = crate::bytecode::vm_bindings::clone_local_value(receiver);
            self.write_reg(dst, recv_val);
            self.write_reg(dst + 1, callee);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_method_named(
        &mut self,
        dst: u16,
        recv_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
    ) -> bool {
        if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            if let Some(callee) = fast_get_named_from_value(self.realm, &self.regs[slot], site) {
                let recv_val = crate::bytecode::vm_bindings::clone_local_value(&self.regs[slot]);
                self.write_reg(dst, recv_val);
                self.write_reg(dst + 1, callee);
                return true;
            }
            return false;
        }
        if let Some(callee) = fast_get_named_from_value(self.realm, self.peek_reg(recv_reg), site) {
            self.write_reg(dst, callee);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_set_named(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        site: &NamedSetSite,
        flags: u8,
    ) -> bool {
        let Some(cache) = site.cache.as_ref() else {
            return false;
        };
        let discard = (flags & 0x80) != 0;
        if (flags & 0x0e) != 0 {
            return self.try_fast_set_named_fused(dst, obj_reg, val_reg, site, cache, flags);
        }
        let object = self.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    store_slot(&mut head[obj_reg as usize], Value::Undefined);
                    return true;
                }
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    tail[0] = restored;
                    return false;
                }
            }
        }
        if let Some(receiver) = object.as_ordinary_object()
            && let Some(OwnDataPropertyWrite::Written) =
                cache.write(receiver, &site.key, self.peek_reg(val_reg))
        {
            let value = self.take_reg(val_reg);
            if dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[inline(never)]
    fn try_fast_set_named_fused(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        site: &NamedSetSite,
        cache: &crate::bytecode::ir::NamedPropertyCache,
        flags: u8,
    ) -> bool {
        let obj_is_local = (flags & 0x02) != 0;
        let obj_is_this = (flags & 0x04) != 0;
        let val_is_local = (flags & 0x08) != 0;
        let discard = (flags & 0x80) != 0;
        if val_is_local
            && (val_reg >= 128 || (self.active.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        if obj_is_this {
            if self.direct_eval_with_stack() {
                return false;
            }
            let Some(receiver_val) = self.initialized_receiver() else {
                return false;
            };
            let Some(receiver) = receiver_val.as_ordinary_object() else {
                return false;
            };
            if self.realm.is_global_object(receiver) {
                return false;
            }
            let receiver = receiver.clone();
            if discard && !val_is_local {
                let value = std::mem::replace(&mut self.regs[val_reg as usize], Value::Undefined);
                match cache.write_owned(&receiver, value) {
                    Ok(OwnDataPropertyWrite::Written) => return true,
                    Ok(_) => unreachable!("write_owned only returns Written"),
                    Err(restored) => {
                        self.regs[val_reg as usize] = restored;
                        return false;
                    }
                }
            }
            if let Some(OwnDataPropertyWrite::Written) =
                cache.write(&receiver, &site.key, &self.regs[val_reg as usize])
            {
                if !discard {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(
                            &self.regs[val_reg as usize],
                        )
                    } else {
                        std::mem::replace(&mut self.regs[val_reg as usize], Value::Undefined)
                    };
                    self.write_reg(dst, out);
                } else if !val_is_local {
                    store_slot(&mut self.regs[val_reg as usize], Value::Undefined);
                }
                return true;
            }
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.active.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let object = self.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    if !obj_is_local {
                        store_slot(&mut head[obj_reg as usize], Value::Undefined);
                    }
                    return true;
                }
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    tail[0] = restored;
                    return false;
                }
            }
        }
        if let Some(receiver) = object.as_ordinary_object()
            && let Some(OwnDataPropertyWrite::Written) =
                cache.write(receiver, &site.key, self.peek_reg(val_reg))
        {
            if discard {
                if !val_is_local {
                    let _ = self.take_reg(val_reg);
                }
                if !obj_is_local {
                    let _ = self.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                } else {
                    self.take_reg(val_reg)
                };
                if !obj_is_local && dst != obj_reg {
                    let _ = self.take_reg(obj_reg);
                }
                self.write_reg(dst, out);
            }
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_set_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        discard: bool,
    ) -> bool {
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if discard && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        store_slot(&mut head[obj_reg as usize], Value::Undefined);
                        return true;
                    }
                    Err(restored) => {
                        tail[0] = restored;
                        return false;
                    }
                }
            }
        }
        match self.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.peek_reg(val_reg)) {
                    let value = self.take_reg(val_reg);
                    if discard {
                        let _ = self.take_reg(obj_reg);
                    } else {
                        if dst != obj_reg {
                            let _ = self.take_reg(obj_reg);
                        }
                        self.write_reg(dst, value);
                    }
                    return true;
                }
                false
            }
            Value::Object(object) if object.is_typed_array_exotic() => {
                self.try_fast_set_typed_array_index(dst, obj_reg, val_reg, index, discard)
            }
            _ => false,
        }
    }

    #[inline(never)]
    fn try_fast_set_typed_array_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        discard: bool,
    ) -> bool {
        let Value::Object(object) = self.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.peek_reg(val_reg),
        ) == Some(true)
        {
            let value = self.take_reg(val_reg);
            if discard {
                let _ = self.take_reg(obj_reg);
            } else {
                if dst != obj_reg {
                    let _ = self.take_reg(obj_reg);
                }
                self.write_reg(dst, value);
            }
            return true;
        }
        false
    }

    #[inline(never)]
    pub(super) fn try_fast_set_prop(
        &mut self,
        dst: u16,
        key_or_zero: u16,
        val_reg: u16,
        imm: u32,
        flags: u8,
    ) -> bool {
        let obj_key_locals = (flags & 0x02) != 0;
        let val_is_local = (flags & 0x04) != 0;
        let discard = (flags & 0x80) != 0;
        let (obj_reg, key_reg) = if obj_key_locals {
            let o = imm as u16;
            let k = (imm >> 16) as u16;
            if o >= 128 || k >= 128 {
                return false;
            }
            let mask = (1_u128 << o) | (1_u128 << k);
            if (self.active.fast_read_locals & mask) != mask {
                return false;
            }
            (o, k)
        } else {
            (dst, key_or_zero)
        };
        if val_is_local
            && (val_reg >= 128 || (self.active.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        let Value::Number(number) = self.peek_reg(key_reg) else {
            return false;
        };
        let Some(index) = array_index_from_number(*number) else {
            return false;
        };
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        if !obj_key_locals {
                            store_slot(&mut head[obj_reg as usize], Value::Undefined);
                            self.regs[key_reg as usize] = Value::Undefined;
                        }
                        return true;
                    }
                    Err(restored) => {
                        tail[0] = restored;
                        return false;
                    }
                }
            }
        }
        match self.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.peek_reg(val_reg)) {
                    if discard {
                        if !val_is_local {
                            let _ = self.take_reg(val_reg);
                        }
                        if !obj_key_locals {
                            self.regs[key_reg as usize] = Value::Undefined;
                            let _ = self.take_reg(obj_reg);
                        }
                    } else {
                        let out = if val_is_local {
                            crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                        } else {
                            self.take_reg(val_reg)
                        };
                        if !obj_key_locals {
                            self.regs[key_reg as usize] = Value::Undefined;
                            if dst != obj_reg {
                                let _ = self.take_reg(obj_reg);
                            }
                        }
                        self.write_reg(dst, out);
                    }
                    return true;
                }
                false
            }
            Value::Object(object) if object.is_typed_array_exotic() => {
                self.try_fast_set_typed_array_prop(dst, obj_reg, key_reg, val_reg, index, flags)
            }
            _ => false,
        }
    }

    #[inline(never)]
    fn try_fast_set_typed_array_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        val_reg: u16,
        index: usize,
        flags: u8,
    ) -> bool {
        let Value::Object(object) = self.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.peek_reg(val_reg),
        ) == Some(true)
        {
            let obj_key_locals = (flags & 0x02) != 0;
            let val_is_local = (flags & 0x04) != 0;
            let discard = (flags & 0x80) != 0;
            if discard {
                if !val_is_local {
                    let _ = self.take_reg(val_reg);
                }
                if !obj_key_locals {
                    self.regs[key_reg as usize] = Value::Undefined;
                    let _ = self.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                } else {
                    self.take_reg(val_reg)
                };
                if !obj_key_locals {
                    self.regs[key_reg as usize] = Value::Undefined;
                    if dst != obj_reg {
                        let _ = self.take_reg(obj_reg);
                    }
                }
                self.write_reg(dst, out);
            }
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        index: usize,
    ) -> bool {
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            let value = match &self.regs[slot] {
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
                self.write_reg(dst, value);
                return true;
            }
            return false;
        }
        let value = match self.peek_reg(obj_reg) {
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
            if dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[inline(never)]
    pub(super) fn try_fast_get_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        flags: u8,
    ) -> bool {
        let obj_is_local = (flags & 0x01) != 0;
        let key_is_local = (flags & 0x02) != 0;
        let assign_dst = (flags & 0x80) != 0;
        if assign_dst && (dst >= 128 || (self.active.fast_assign_locals & (1_u128 << dst)) == 0) {
            return false;
        }
        if key_is_local
            && (key_reg >= 128 || (self.active.fast_read_locals & (1_u128 << key_reg)) == 0)
        {
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.active.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let value = match self.peek_reg(key_reg) {
            Value::Number(number) => {
                let Some(index) = array_index_from_number(*number) else {
                    return false;
                };
                if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                    return false;
                }
                match self.peek_reg(obj_reg) {
                    Value::Array(elements) => elements.direct_dense_index_value(index),
                    Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                        Some(crate::typed_array::integer_indexed_value(object, index))
                    }
                    Value::String(text) => text
                        .unit_at(index)
                        .map(|u| Value::String(crate::JsString::from_code_unit(u))),
                    _ => None,
                }
            }
            Value::String(name) => match self.peek_reg(obj_reg) {
                Value::Object(receiver)
                    if !crate::symbol::is_symbol_primitive(receiver)
                        && !receiver.is_typed_array_exotic() =>
                {
                    match receiver.own_data_property_read_string(name) {
                        crate::value::OwnDataPropertyRead::Data(value) => Some(value),
                        crate::value::OwnDataPropertyRead::Missing
                            if receiver.prototype_slot().is_none() =>
                        {
                            Some(Value::Undefined)
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(value) = value {
            if !key_is_local && dst != key_reg {
                let _ = self.take_reg(key_reg);
            }
            if !obj_is_local && dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }
}

#[inline(always)]
fn fast_get_named_from_value(realm: &Realm, object: &Value, site: &NamedGetSite) -> Option<Value> {
    if site.is_length {
        match object {
            Value::Array(array) => return Some(Value::Number(array.len() as f64)),
            Value::String(text) => return Some(Value::Number(text.len_units() as f64)),
            _ => {}
        }
    }
    match object {
        Value::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get(receiver)
        }
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) | Value::String(_) => {
            fast_get_named_non_object(realm, object, site)
        }
        _ => None,
    }
}

#[inline(never)]
fn fast_get_named_non_object(realm: &Realm, object: &Value, site: &NamedGetSite) -> Option<Value> {
    match object {
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) => {
            site.cache.get_value(object, None)
        }
        Value::String(_) if site.is_non_index => {
            let proto = realm.string_prototype_ref()?;
            site.cache.get(proto)
        }
        _ => None,
    }
}
