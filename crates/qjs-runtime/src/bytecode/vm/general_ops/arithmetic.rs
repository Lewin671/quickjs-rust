use super::super::Vm;
use super::get_constant;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_OP_MASK, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL,
    FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK, FLAG_UPDATE_POSTFIX,
    FLAG_UPDATE_PRODUCE_VALUE, RegOp, decode_binary_op, decode_unary_op, decode_update_op,
};
use crate::{RuntimeError, Value, is_truthy};
use qjs_ast::{BinaryOp, UnaryOp, UpdateOp};

impl Vm<'_, '_> {
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_to_numeric(
        &mut self,
        dst: u16,
        src: u16,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.eval_to_numeric_value(value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_unary(
        &mut self,
        dst: u16,
        src: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let op: UnaryOp = decode_unary_op(flags & FLAG_UNARY_OP_MASK);
        let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let Some(value) = self.load_src_reg_or_local(src, src_is_local)? else {
            return Ok(());
        };
        let result = self.eval_unary_value(op, value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_update(
        &mut self,
        dst: u16,
        src: u16,
        op: UpdateOp,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.eval_update_value(op, value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    fn eval_and_store_binary(
        &mut self,
        dst: u16,
        left: Value,
        op: BinaryOp,
        right: Value,
        assign_dst: bool,
    ) -> Result<Option<Value>, RuntimeError> {
        let value = self.eval_binary_values_with_fused_target(
            left,
            op,
            right,
            assign_dst.then_some(dst as usize),
        )?;
        if assign_dst {
            let slot = dst as usize;
            self.eval_assign_local_op(slot, value)?;
            self.populate_local_global_store_cache(slot);
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_binary(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        op: BinaryOp,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
        let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
        let temp_right = (!rhs_local).then(|| self.take_reg(right_reg));
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => self.load_local_and_cache(left_reg as usize)?,
            };
            let right = match temp_right {
                Some(v) => v,
                None => self.load_local_and_cache(right_reg as usize)?,
            };
            self.eval_and_store_binary(dst, left, op, right, assign_dst)
        })();
        if let Some(Some(value)) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_binary_const(
        &mut self,
        constants: &[Value],
        dst: u16,
        left_reg: u16,
        const_idx: usize,
        op: BinaryOp,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => self.load_local_and_cache(left_reg as usize)?,
            };
            let right = get_constant(constants, const_idx)?;
            self.eval_and_store_binary(dst, left, op, right, assign_dst)
        })();
        if let Some(Some(value)) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    fn finish_compare_jump_false(
        &mut self,
        dst: u16,
        result: Result<Value, RuntimeError>,
        pop_fallthrough: bool,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        let cond = is_truthy(&value);
        if !cond || !pop_fallthrough {
            self.write_reg(dst, value);
        }
        if !cond {
            self.jump_to(target)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_compare_jump_false(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        flags: u8,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let rhs_local = (flags & FLAG_CMP_RHS_LOCAL) != 0;
        let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
        let temp_right = (!rhs_local).then(|| self.take_reg(right_reg));
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => self.load_local_and_cache(left_reg as usize)?,
            };
            let right = match temp_right {
                Some(v) => v,
                None => self.load_local_and_cache(right_reg as usize)?,
            };
            self.eval_binary_values(left, op, right)
        })();
        self.finish_compare_jump_false(dst, result, pop_fallthrough, target)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_update_local(
        &mut self,
        slot: usize,
        dst: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let op = decode_update_op(flags & FLAG_UPDATE_OP_MASK);
        let produce_value = (flags & FLAG_UPDATE_PRODUCE_VALUE) != 0;
        let postfix = (flags & FLAG_UPDATE_POSTFIX) != 0;
        if !produce_value
            && self.active.active_reference_count == 0
            && slot < 128
            && self.try_update_captured_number(slot, op)
        {
            return Ok(());
        }
        let result = (|| {
            let value = self.eval_load_local_op(slot)?;
            let numeric = self.eval_to_numeric_value(value)?;
            let updated = self.eval_update_value(op, numeric.clone())?;
            let out = if produce_value {
                Some(if postfix { numeric } else { updated.clone() })
            } else {
                None
            };
            self.eval_assign_local_op(slot, updated)?;
            Ok(out)
        })();
        if let Some(out) = self.handle_runtime_result(result)? {
            self.populate_local_global_store_cache(slot);
            if let Some(value) = out {
                self.write_reg(dst, value);
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_compare_const_jump_false(
        &mut self,
        constants: &[Value],
        dst: u16,
        left_reg: u16,
        const_idx: usize,
        flags: u8,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => self.load_local_and_cache(left_reg as usize)?,
            };
            let right = get_constant(constants, const_idx)?;
            self.eval_binary_values(left, op, right)
        })();
        self.finish_compare_jump_false(dst, result, pop_fallthrough, target)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_jump_if_local(
        &mut self,
        op: RegOp,
        slot: usize,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let load = self.eval_load_local_op(slot);
        let Some(value) = self.handle_runtime_result(load)? else {
            return Ok(());
        };
        let take = match op {
            RegOp::JumpIfFalse => !is_truthy(&value),
            RegOp::JumpIfTrue => is_truthy(&value),
            RegOp::JumpIfNotNullish => !value.is_nullish(),
            _ => unreachable!("non-branch passed to op_jump_if_local"),
        };
        if take {
            self.jump_to(target)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_binary_global(
        &mut self,
        constants: &[Value],
        strings: &[String],
        global_caches: &[GlobalBindingCache],
        dst: u16,
        lhs_idx: usize,
        rhs_idx: usize,
        rhs_kind: u8,
        op: BinaryOp,
        store_mode: u8,
    ) -> Result<(), RuntimeError> {
        let (left, right) = if rhs_kind == 3 {
            let res = self.eval_load_local_op(lhs_idx);
            let Some(left) = self.handle_runtime_result(res)? else {
                return Ok(());
            };
            self.populate_local_global_load_cache(lhs_idx);
            let Some(right) =
                self.eval_load_global_value(&strings[rhs_idx], &global_caches[rhs_idx])?
            else {
                return Ok(());
            };
            (left, right)
        } else {
            let Some(left) =
                self.eval_load_global_value(&strings[lhs_idx], &global_caches[lhs_idx])?
            else {
                return Ok(());
            };
            let right = match rhs_kind {
                0 => {
                    let Some(val) =
                        self.eval_load_global_value(&strings[rhs_idx], &global_caches[rhs_idx])?
                    else {
                        return Ok(());
                    };
                    val
                }
                1 => {
                    let res = self.eval_load_local_op(rhs_idx);
                    let Some(val) = self.handle_runtime_result(res)? else {
                        return Ok(());
                    };
                    self.populate_local_global_load_cache(rhs_idx);
                    val
                }
                _ => get_constant(constants, rhs_idx)?,
            };
            (left, right)
        };
        let assign_dst = store_mode == 1;
        let result = (|| {
            if op == BinaryOp::Add
                && store_mode >= 2
                && !self.direct_eval_with_stack()
                && crate::bytecode::vm_string_append::is_appendable(&right)
                && let crate::ValueView::String(left_str) = left.view()
            {
                let fallback_slot = (store_mode == 4).then_some(dst as usize);
                self.prepare_fused_global_string_reuse(&strings[lhs_idx], fallback_slot, left_str);
            }
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            match store_mode {
                0 => Ok(Some(value)),
                1 => {
                    let slot = dst as usize;
                    self.eval_assign_local_op(slot, value)?;
                    self.populate_local_global_store_cache(slot);
                    Ok(None)
                }
                2 => {
                    let name = &strings[lhs_idx];
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, true, value)?;
                    } else {
                        self.store_global_strict(name, value)?;
                    }
                    Ok(None)
                }
                3 => {
                    let name = &strings[lhs_idx];
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, false, value)?;
                    } else {
                        self.store_global_sloppy_at_slot(dst as usize, name, value)?;
                    }
                    Ok(None)
                }
                _ => {
                    let name = &strings[lhs_idx];
                    self.store_local_or_global_sloppy(dst as usize, name, value)?;
                    Ok(None)
                }
            }
        })();
        if let Some(maybe_val) = self.handle_runtime_result(result)? {
            if let Some(value) = maybe_val {
                self.write_reg(dst, value);
            } else if store_mode >= 2
                && self.can_populate_global_cache()
                && (store_mode != 4
                    || (global_caches[lhs_idx].sloppy_fallback_slot == dst
                        && !self.is_local_initialized(dst as usize)))
            {
                self.populate_global_store_cache_and_refresh(
                    &global_caches[lhs_idx],
                    &strings[lhs_idx],
                );
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_compare_global_const_jump_false(
        &mut self,
        constants: &[Value],
        dst: u16,
        name: &str,
        cache: &GlobalBindingCache,
        const_idx: usize,
        op: BinaryOp,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let Some(left) = self.eval_load_global_value(name, cache)? else {
            return Ok(());
        };
        let right = get_constant(constants, const_idx)?;
        let result = self.eval_binary_values(left, op, right);
        self.finish_compare_jump_false(dst, result, true, target)
    }
}
