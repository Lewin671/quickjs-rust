//! Property-access and call lowering methods for [`Lowerer`].
//!
//! Separated from [`super::operand_resolve`] to keep both files reviewable and
//! well below the repository file-size budget while sharing the same virtual
//! operand stack and materialization invariants.

use std::rc::Rc;

use qjs_ast::{BinaryOp, UnaryOp};

use crate::binding::ScopeId;
use crate::bytecode::ir::{NamedPropertyCache, Op, PropertyNameId, decode_index_receiver};
use crate::bytecode::reg_code::{
    FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_CALL_CONTIGUOUS_TEMPS, FLAG_DST_ASSIGN_LOCAL,
    FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL, FLAG_GET_METHOD_GLOBAL_RECV,
    FLAG_GET_METHOD_GUARDED_MATH_BINARY, FLAG_GET_METHOD_GUARDED_MATH_UNARY, FLAG_GET_OBJ_LOCAL,
    FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_STRICT, FLAG_SET_VAL_LOCAL,
    FLAG_SRC_LOCAL, FLAG_UNARY_SRC_LOCAL, GuardedMathBinaryOp, MAX_CONTIGUOUS_CALL_ARGC, NO_REG,
    RegInst, RegOp, encode_binary_op, encode_unary_op,
};

use super::operand_resolve::{CtmpAlias, DstTarget, Lowerer, VirtualOp};

fn detect_same_block_guarded_math_flag(
    base_d: usize,
    allow_binary: bool,
    rest_ops: &[Option<Op>],
    rest_pinned: &[bool],
    rest_hard_barrier: &[bool],
    rest_has_ref: &[bool],
) -> u8 {
    let mut cur_d = base_d + 2;
    for idx in 0..rest_ops.len() {
        if rest_pinned[idx] || rest_hard_barrier[idx] || rest_has_ref[idx] {
            return 0;
        }
        let Some(op) = rest_ops[idx].as_ref() else {
            return 0;
        };
        if cur_d == base_d + 3 && matches!(op, Op::CallResolvedGuardedMathUnary) {
            return FLAG_GET_METHOD_GUARDED_MATH_UNARY;
        }
        if allow_binary && cur_d == base_d + 4 && matches!(op, Op::CallResolved(2)) {
            return FLAG_GET_METHOD_GUARDED_MATH_BINARY;
        }
        if matches!(
            op,
            Op::Jump(_)
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::JumpIfNotNullish(_)
                | Op::Return
                | Op::Throw
                | Op::ThrowReferenceError(_)
                | Op::AbruptJump(_)
                | Op::BindingBoundary { .. }
                | Op::FreshIterationScope(_)
                | Op::EnterWith
                | Op::ExitWith
                | Op::EnterDisposableScope
                | Op::DisposeScope
                | Op::DisposeAsyncStep
                | Op::FunctionPrologueEnd
                | Op::EnterTry { .. }
                | Op::ExitTry
                | Op::BeginFinally(_)
                | Op::EndFinally
                | Op::Yield
                | Op::YieldDelegate { .. }
                | Op::Await
        ) {
            return 0;
        }
        let effect = super::stack_effect(op);
        if !effect.falls_through {
            return 0;
        }
        let touch = effect.pops.max(effect.peek);
        if cur_d < base_d + 2 + touch {
            return 0;
        }
        cur_d = cur_d - effect.pops + effect.pushes;
    }
    0
}

impl Lowerer<'_> {
    pub(super) fn finish_dst_target(&mut self, dst: u16, target: Option<DstTarget>) {
        match target {
            Some(DstTarget {
                slot,
                keep_value: true,
                ..
            }) => {
                self.vstack.push(VirtualOp::Local {
                    slot,
                    stable: true,
                    fast_local: true,
                    non_sloppy: true,
                });
            }
            Some(_) => {}
            None => {
                self.vstack.push(VirtualOp::Reg { reg: dst });
            }
        }
    }

    pub(super) fn lower_get_prop_named(
        &mut self,
        key: Rc<str>,
        name: PropertyNameId,
        cache: NamedPropertyCache,
        dst_target: Option<DstTarget>,
        scope: ScopeId,
    ) {
        if let Some(slot) = cache.local_slot() {
            let base_d = self.vstack.len();
            if let Some(target) = dst_target {
                self.materialize_local_slot(target.slot, base_d, scope);
            }
            self.prepare_effect_below(base_d, scope);
            let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
            let assign_flag = if dst_target.is_some() {
                FLAG_DST_ASSIGN_LOCAL
            } else {
                0
            };
            let site_idx = self.intern_named_get(key, name, cache);
            match self.ctmp_alias(slot) {
                Some(CtmpAlias::This) => {
                    self.emit(
                        RegInst::full(RegOp::GetThisPropNamed, assign_flag, dst, 0, 0, site_idx),
                        scope,
                    );
                }
                Some(CtmpAlias::Local(src_slot)) => {
                    self.emit(
                        RegInst::full(
                            RegOp::GetPropNamed,
                            assign_flag,
                            dst,
                            NO_REG,
                            src_slot,
                            site_idx,
                        ),
                        scope,
                    );
                }
                None => {
                    self.emit(
                        RegInst::full(
                            RegOp::GetPropNamed,
                            assign_flag,
                            dst,
                            NO_REG,
                            u16::try_from(slot).expect("local receiver u16"),
                            site_idx,
                        ),
                        scope,
                    );
                }
            }
            self.finish_dst_target(dst, dst_target);
            return;
        }
        let obj = self.vstack.pop().expect("GetPropNamed receiver");
        let base_d = self.vstack.len();
        if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);
        let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
        let assign_flag = if dst_target.is_some() {
            FLAG_DST_ASSIGN_LOCAL
        } else {
            0
        };
        let site_idx = self.intern_named_get(key, name, cache);
        match obj {
            VirtualOp::This { .. } => {
                self.emit(
                    RegInst::full(RegOp::GetThisPropNamed, assign_flag, dst, 0, 0, site_idx),
                    scope,
                );
            }
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                self.emit(
                    RegInst::full(
                        RegOp::GetPropNamed,
                        assign_flag,
                        dst,
                        NO_REG,
                        slot,
                        site_idx,
                    ),
                    scope,
                );
            }
            other => {
                let obj_reg = self.materialize_value(other, self.temp(base_d), scope);
                self.emit(
                    RegInst::full(
                        RegOp::GetPropNamed,
                        assign_flag,
                        dst,
                        obj_reg,
                        NO_REG,
                        site_idx,
                    ),
                    scope,
                );
            }
        }
        self.finish_dst_target(dst, dst_target);
    }

    pub(super) fn lower_get_prop_index(
        &mut self,
        encoded: usize,
        dst_target: Option<DstTarget>,
        scope: ScopeId,
    ) {
        let (index, local_slot) = decode_index_receiver(encoded);
        let index_u32 = u32::try_from(index).expect("property index u32");
        if let Some(slot) = local_slot {
            let base_d = self.vstack.len();
            if let Some(target) = dst_target {
                self.materialize_local_slot(target.slot, base_d, scope);
            }
            self.prepare_effect_below(base_d, scope);
            let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
            let assign_flag = if dst_target.is_some() {
                FLAG_DST_ASSIGN_LOCAL
            } else {
                0
            };
            match self.ctmp_alias(slot) {
                Some(CtmpAlias::This) => {
                    let obj_reg = self.materialize_value(
                        VirtualOp::This { stable: true },
                        self.temp(base_d),
                        scope,
                    );
                    self.emit(
                        RegInst::full(
                            RegOp::GetPropIndex,
                            assign_flag,
                            dst,
                            obj_reg,
                            NO_REG,
                            index_u32,
                        ),
                        scope,
                    );
                }
                Some(CtmpAlias::Local(src_slot)) => {
                    self.emit(
                        RegInst::full(
                            RegOp::GetPropIndex,
                            assign_flag,
                            dst,
                            NO_REG,
                            src_slot,
                            index_u32,
                        ),
                        scope,
                    );
                }
                None => {
                    self.emit(
                        RegInst::full(
                            RegOp::GetPropIndex,
                            assign_flag,
                            dst,
                            NO_REG,
                            u16::try_from(slot).expect("local receiver u16"),
                            index_u32,
                        ),
                        scope,
                    );
                }
            }
            self.finish_dst_target(dst, dst_target);
            return;
        }
        let obj = self.vstack.pop().expect("GetPropIndex receiver");
        let base_d = self.vstack.len();
        if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);
        let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
        let assign_flag = if dst_target.is_some() {
            FLAG_DST_ASSIGN_LOCAL
        } else {
            0
        };
        match obj {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                self.emit(
                    RegInst::full(
                        RegOp::GetPropIndex,
                        assign_flag,
                        dst,
                        NO_REG,
                        slot,
                        index_u32,
                    ),
                    scope,
                );
            }
            other => {
                let obj_reg = self.materialize_value(other, self.temp(base_d), scope);
                self.emit(
                    RegInst::full(
                        RegOp::GetPropIndex,
                        assign_flag,
                        dst,
                        obj_reg,
                        NO_REG,
                        index_u32,
                    ),
                    scope,
                );
            }
        }
        self.finish_dst_target(dst, dst_target);
    }

    pub(super) fn lower_get_prop(&mut self, dst_target: Option<DstTarget>, scope: ScopeId) {
        let key = self.vstack.pop().expect("GetProp key");
        let obj = self.vstack.pop().expect("GetProp obj");
        let base_d = self.vstack.len();
        if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);

        let key_impure_mat = !matches!(
            key,
            VirtualOp::Local {
                fast_local: true,
                ..
            }
        ) && !key.is_pure_or_materialized();
        let (obj_reg, obj_flag) = match obj {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } if !key_impure_mat || obj.is_stable_operand() => (slot, FLAG_GET_OBJ_LOCAL),
            other => (self.materialize_value(other, self.temp(base_d), scope), 0),
        };
        let (key_reg, key_flag) = match key {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => (slot, FLAG_GET_KEY_LOCAL),
            other => (
                self.materialize_value(other, self.temp(base_d + 1), scope),
                0,
            ),
        };
        let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
        let assign_flag = if dst_target.is_some() {
            FLAG_GET_ASSIGN_DST
        } else {
            0
        };
        self.emit(
            RegInst::full(
                RegOp::GetProp,
                obj_flag | key_flag | assign_flag,
                dst,
                obj_reg,
                key_reg,
                0,
            ),
            scope,
        );
        self.finish_dst_target(dst, dst_target);
    }

    pub(super) fn lower_set_prop(&mut self, is_strict: bool, discard: bool, scope: ScopeId) {
        let val = self.vstack.pop().expect("SetProp val");
        let key = self.vstack.pop().expect("SetProp key");
        let obj = self.vstack.pop().expect("SetProp obj");
        let base_d = self.vstack.len();
        self.prepare_effect_below(base_d, scope);

        let dst = self.temp(base_d);
        let mut flags = u8::from(is_strict) * FLAG_SET_STRICT;
        if discard {
            flags |= FLAG_SET_DISCARD;
        }
        let mut imm = 0_u32;

        let val_impure_mat = !matches!(
            val,
            VirtualOp::Local {
                fast_local: true,
                ..
            }
        ) && !val.is_pure_or_materialized();
        let key_impure_mat = !matches!(
            key,
            VirtualOp::Local {
                fast_local: true,
                ..
            }
        ) && !key.is_pure_or_materialized();

        match obj {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } if !(key_impure_mat || val_impure_mat) || obj.is_stable_operand() => {
                flags |= FLAG_SET_OBJ_LOCAL;
                imm |= u32::from(slot);
            }
            other => {
                self.materialize_value(other, dst, scope);
            }
        }
        let key_reg = match key {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } if !val_impure_mat || key.is_stable_operand() => {
                flags |= FLAG_SET_KEY_LOCAL;
                imm |= u32::from(slot) << 16;
                0
            }
            other => self.materialize_value(other, self.temp(base_d + 1), scope),
        };
        let val_reg = match val {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                flags |= FLAG_SET_VAL_LOCAL;
                slot
            }
            other => self.materialize_value(other, self.temp(base_d + 2), scope),
        };
        self.emit(
            RegInst::full(RegOp::SetProp, flags, dst, key_reg, val_reg, imm),
            scope,
        );
        if !discard {
            self.vstack.push(VirtualOp::Reg { reg: dst });
        }
    }

    pub(super) fn lower_set_prop_named(
        &mut self,
        key: Rc<str>,
        name: PropertyNameId,
        cache: Option<NamedPropertyCache>,
        is_strict: bool,
        discard: bool,
        scope: ScopeId,
    ) {
        let val = self.vstack.pop().expect("SetPropNamed val");
        let obj = self.vstack.pop().expect("SetPropNamed obj");
        let base_d = self.vstack.len();
        self.prepare_effect_below(base_d, scope);

        let dst = self.temp(base_d);
        let mut flags = u8::from(is_strict) * FLAG_SET_STRICT;
        if discard {
            flags |= FLAG_SET_DISCARD;
        }
        let val_impure_mat = !matches!(
            val,
            VirtualOp::Local {
                fast_local: true,
                ..
            }
        ) && !val.is_pure_or_materialized();
        let obj_reg = match obj {
            VirtualOp::This { .. } if !val_impure_mat || obj.is_stable_operand() => {
                flags |= FLAG_SET_NAMED_OBJ_THIS;
                NO_REG
            }
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } if !val_impure_mat || obj.is_stable_operand() => {
                flags |= FLAG_SET_NAMED_OBJ_LOCAL;
                slot
            }
            other => self.materialize_value(other, dst, scope),
        };
        let val_reg = match val {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                flags |= FLAG_SET_NAMED_VAL_LOCAL;
                slot
            }
            other => self.materialize_value(other, self.temp(base_d + 1), scope),
        };
        let site_idx = self.intern_named_set(key, name, cache);
        self.emit(
            RegInst::full(RegOp::SetPropNamed, flags, dst, obj_reg, val_reg, site_idx),
            scope,
        );
        if !discard {
            self.vstack.push(VirtualOp::Reg { reg: dst });
        }
    }

    pub(super) fn lower_set_prop_index(
        &mut self,
        index: usize,
        is_strict: bool,
        discard: bool,
        scope: ScopeId,
    ) {
        let index_u32 = u32::try_from(index).expect("property index u32");
        let val = self.vstack.pop().expect("SetPropIndex val");
        let obj = self.vstack.pop().expect("SetPropIndex obj");
        let base_d = self.vstack.len();
        self.prepare_effect_below(base_d, scope);

        let dst = self.temp(base_d);
        let mut flags = u8::from(is_strict) * FLAG_SET_STRICT;
        if discard {
            flags |= FLAG_SET_DISCARD;
        }
        let val_impure_mat = !matches!(
            val,
            VirtualOp::Local {
                fast_local: true,
                ..
            }
        ) && !val.is_pure_or_materialized();
        let obj_reg = match obj {
            VirtualOp::This { .. } if !val_impure_mat || obj.is_stable_operand() => {
                flags |= FLAG_SET_NAMED_OBJ_THIS;
                NO_REG
            }
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } if !val_impure_mat || obj.is_stable_operand() => {
                flags |= FLAG_SET_NAMED_OBJ_LOCAL;
                slot
            }
            other => self.materialize_value(other, dst, scope),
        };
        let val_reg = match val {
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                flags |= FLAG_SET_NAMED_VAL_LOCAL;
                slot
            }
            other => self.materialize_value(other, self.temp(base_d + 1), scope),
        };
        self.emit(
            RegInst::full(RegOp::SetPropIndex, flags, dst, obj_reg, val_reg, index_u32),
            scope,
        );
        if !discard {
            self.vstack.push(VirtualOp::Reg { reg: dst });
        }
    }

    pub(super) fn lower_call(&mut self, argc: usize, d: usize, discard: bool, scope: ScopeId) {
        let base_d = d - argc - 1;
        let discard_flag = if discard { 0x40 } else { 0 };
        if argc <= 2 {
            let callee_ok = match &self.vstack[base_d] {
                VirtualOp::Local { slot, .. } => self.can_call_local_callee(*slot as usize),
                VirtualOp::Global { .. } => true,
                _ => false,
            };
            let args_ok = callee_ok
                && (0..argc).all(|k| {
                    matches!(
                        self.vstack[base_d + 1 + k],
                        VirtualOp::Local {
                            fast_local: true,
                            ..
                        } | VirtualOp::Reg { .. }
                            | VirtualOp::Const { .. }
                    )
                });
            if args_ok {
                let mut raw_args: [Option<VirtualOp>; 2] = [None, None];
                for k in (0..argc).rev() {
                    raw_args[k] = self.vstack.pop();
                }
                let callee = self.vstack.pop().expect("call callee");
                debug_assert_eq!(self.vstack.len(), base_d);
                self.prepare_effect_below(base_d, scope);

                let mut resolve_arg = |k: usize, temp_bit: u8| -> (u16, u8) {
                    match raw_args[k].take() {
                        None => (NO_REG, 0),
                        Some(VirtualOp::Local { slot, .. }) => (slot, 0),
                        Some(VirtualOp::Reg { reg }) => {
                            debug_assert!(reg >= self.num_locals as u16);
                            (reg, temp_bit)
                        }
                        Some(VirtualOp::Const { const_idx }) => {
                            let reg = self.temp(base_d + 1 + k);
                            self.emit(RegInst::op_a_imm(RegOp::LoadConst, reg, const_idx), scope);
                            (reg, temp_bit)
                        }
                        Some(_) => unreachable!("checked arg kind"),
                    }
                };
                let (arg0, arg0_flag) = resolve_arg(0, FLAG_CALL_ARG0_TEMP);
                let (arg1, arg1_flag) = resolve_arg(1, FLAG_CALL_ARG1_TEMP);
                let flags = (argc as u8) | discard_flag | arg0_flag | arg1_flag;
                let dst = self.temp(base_d);
                match callee {
                    VirtualOp::Local {
                        slot: callee_slot, ..
                    } => {
                        self.emit(
                            RegInst::full(
                                RegOp::CallLocal,
                                flags,
                                dst,
                                callee_slot,
                                arg0,
                                u32::from(arg1),
                            ),
                            scope,
                        );
                    }
                    VirtualOp::Global { name } => {
                        let sidx = self.tables.intern_string(name);
                        self.emit(
                            RegInst::full(RegOp::CallGlobal, flags, dst, arg0, arg1, sidx),
                            scope,
                        );
                    }
                    _ => unreachable!("checked callee kind"),
                }
                if !discard {
                    self.vstack.push(VirtualOp::Reg { reg: dst });
                }
                return;
            }
        } else if argc <= MAX_CONTIGUOUS_CALL_ARGC {
            let callee_ok = match &self.vstack[base_d] {
                VirtualOp::Local { slot, .. } => self.can_call_local_callee(*slot as usize),
                VirtualOp::Global { .. } => true,
                _ => false,
            };
            // Materializing argument `LoadLocal` instructions before the call
            // instruction is only ECMA-262 order-preserving when either the
            // callee load itself is guaranteed pure/non-throwing (`stable`) or
            // each argument local is initialized and unaliased (`stable`).
            let callee_stable =
                matches!(self.vstack[base_d], VirtualOp::Local { stable: true, .. });
            let args_ok = callee_ok
                && (0..argc).all(|k| match self.vstack[base_d + 1 + k] {
                    VirtualOp::Local {
                        fast_local: true,
                        stable,
                        ..
                    } => callee_stable || stable,
                    VirtualOp::Reg { .. } | VirtualOp::Const { .. } => true,
                    _ => false,
                });
            if args_ok {
                let mut raw_args: Vec<VirtualOp> = self.vstack.drain(base_d + 1..d).collect();
                let callee = self.vstack.pop().expect("call callee");
                debug_assert_eq!(self.vstack.len(), base_d);
                self.prepare_effect_below(base_d, scope);
                for (k, arg) in raw_args.drain(..).enumerate() {
                    let arg_reg = self.temp(base_d + 1 + k);
                    let mat = self.materialize_value(arg, arg_reg, scope);
                    debug_assert_eq!(mat, arg_reg);
                }
                let dst = self.temp(base_d);
                let flags = FLAG_CALL_CONTIGUOUS_TEMPS | discard_flag;
                match callee {
                    VirtualOp::Local {
                        slot: callee_slot, ..
                    } => {
                        self.emit(
                            RegInst::full(
                                RegOp::CallLocal,
                                flags,
                                dst,
                                callee_slot,
                                argc as u16,
                                0,
                            ),
                            scope,
                        );
                    }
                    VirtualOp::Global { name } => {
                        let sidx = self.tables.intern_string(name);
                        self.emit(
                            RegInst::full(RegOp::CallGlobal, flags, dst, argc as u16, 0, sidx),
                            scope,
                        );
                    }
                    _ => unreachable!("checked callee kind"),
                }
                if !discard {
                    self.vstack.push(VirtualOp::Reg { reg: dst });
                }
                return;
            }
        }

        self.prepare_effect_below(base_d, scope);
        for i in base_d..d {
            self.materialize_at(i, scope);
        }
        self.vstack.truncate(base_d);
        let dst = self.temp(base_d);
        self.emit(
            RegInst::full(
                RegOp::Call,
                discard_flag,
                dst,
                dst,
                0,
                u32::try_from(argc).expect("call argc u32"),
            ),
            scope,
        );
        if !discard {
            self.vstack.push(VirtualOp::Reg { reg: dst });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_dup_get_method(
        &mut self,
        key: Rc<str>,
        name: PropertyNameId,
        cache: NamedPropertyCache,
        rest_ops: &[Option<Op>],
        rest_pinned: &[bool],
        rest_hard_barrier: &[bool],
        rest_has_ref: &[bool],
        scope: ScopeId,
    ) {
        let top = self.vstack.pop().expect("Dup operand");
        self.prepare_effect_below(self.vstack.len(), scope);
        let base_d = self.vstack.len();
        let is_math_global = matches!(&top, VirtualOp::Global { name } if name == "Math");
        let math_bin_op = is_math_global
            .then(|| GuardedMathBinaryOp::from_name(&key))
            .flatten();
        let site_idx = self.intern_named_get(key, name, cache);
        match top {
            VirtualOp::This { .. } => {
                let dst = self.temp(base_d);
                self.emit(
                    RegInst::op_a_imm(RegOp::GetThisMethodNamed, dst, site_idx),
                    scope,
                );
                self.vstack.push(VirtualOp::Reg { reg: dst });
                self.vstack.push(VirtualOp::Reg { reg: dst + 1 });
            }
            VirtualOp::Local {
                slot,
                fast_local: true,
                ..
            } => {
                let dst = self.temp(base_d);
                self.emit(
                    RegInst::full(RegOp::GetMethodNamed, 0, dst, NO_REG, slot, site_idx),
                    scope,
                );
                self.vstack.push(VirtualOp::Reg { reg: dst });
                self.vstack.push(VirtualOp::Reg { reg: dst + 1 });
            }
            VirtualOp::Global { name: global_name } => {
                let sidx = self.tables.intern_string(global_name);
                if let Ok(gidx_u16) = u16::try_from(sidx) {
                    let guarded_flag = if is_math_global {
                        detect_same_block_guarded_math_flag(
                            base_d,
                            math_bin_op.is_some(),
                            rest_ops,
                            rest_pinned,
                            rest_hard_barrier,
                            rest_has_ref,
                        )
                    } else {
                        0
                    };
                    let recv_reg = self.temp(base_d);
                    self.emit(
                        RegInst::full(
                            RegOp::GetMethodNamed,
                            FLAG_GET_METHOD_GLOBAL_RECV | guarded_flag,
                            recv_reg,
                            NO_REG,
                            gidx_u16,
                            site_idx,
                        ),
                        scope,
                    );
                    self.vstack.push(VirtualOp::Reg { reg: recv_reg });
                    self.vstack.push(VirtualOp::Reg { reg: recv_reg + 1 });
                    if let Some(op) = math_bin_op {
                        self.pending_math_binary.push((base_d, op));
                    }
                } else {
                    let recv_reg = self.temp(base_d);
                    self.emit(RegInst::op_a_imm(RegOp::LoadGlobal, recv_reg, sidx), scope);
                    let callee_reg = self.temp(base_d + 1);
                    self.emit(
                        RegInst::full(
                            RegOp::GetMethodNamed,
                            0,
                            callee_reg,
                            recv_reg,
                            NO_REG,
                            site_idx,
                        ),
                        scope,
                    );
                    self.vstack.push(VirtualOp::Reg { reg: recv_reg });
                    self.vstack.push(VirtualOp::Reg { reg: callee_reg });
                    if let Some(op) = math_bin_op {
                        self.pending_math_binary.push((base_d, op));
                    }
                }
            }
            other => {
                let recv_reg = self.temp(base_d);
                self.materialize_value(other, recv_reg, scope);
                let callee_reg = self.temp(base_d + 1);
                self.emit(
                    RegInst::full(
                        RegOp::GetMethodNamed,
                        0,
                        callee_reg,
                        recv_reg,
                        NO_REG,
                        site_idx,
                    ),
                    scope,
                );
                self.vstack.push(VirtualOp::Reg { reg: recv_reg });
                self.vstack.push(VirtualOp::Reg { reg: callee_reg });
            }
        }
    }

    pub(super) fn prune_pending_math_binary(&mut self, op_ref: &Op, d: usize) {
        if !self.pending_math_binary.is_empty() && !matches!(op_ref, Op::CallResolved(2)) {
            let effect = super::stack_effect(op_ref);
            let min_d = d.saturating_sub(effect.pops.max(effect.peek));
            self.pending_math_binary.retain(|&(b, _)| b + 2 <= min_d);
        }
    }

    pub(super) fn lower_call_resolved(
        &mut self,
        argc: usize,
        base_d: usize,
        d: usize,
        discard: bool,
        scope: ScopeId,
    ) {
        self.pending_math_binary.retain(|&(b, _)| b <= base_d);
        if argc == 2
            && let Some(&(b, math_op)) = self.pending_math_binary.last()
            && b == base_d
        {
            self.pending_math_binary.pop();
            let discard_flag = if discard { 0x40 } else { 0 };
            self.prepare_effect_below(base_d, scope);
            for i in base_d..d {
                self.materialize_at(i, scope);
            }
            self.vstack.truncate(base_d);
            let dst = self.temp(base_d);
            self.emit(
                RegInst::full(
                    RegOp::CallResolvedGuardedMathUnary,
                    (math_op as u8) | discard_flag,
                    dst,
                    dst,
                    0,
                    2,
                ),
                scope,
            );
            if !discard {
                self.vstack.push(VirtualOp::Reg { reg: dst });
            }
            return;
        }
        self.pending_math_binary.retain(|&(b, _)| b < base_d);
        self.lower_call_like(RegOp::CallResolved, argc, base_d, d, discard, scope);
    }

    pub(super) fn lower_call_like(
        &mut self,
        op: RegOp,
        argc: usize,
        base_d: usize,
        d: usize,
        discard: bool,
        scope: ScopeId,
    ) {
        let discard_flag = if discard { 0x40 } else { 0 };
        self.prepare_effect_below(base_d, scope);
        for i in base_d..d {
            self.materialize_at(i, scope);
        }
        self.vstack.truncate(base_d);
        let dst = self.temp(base_d);
        self.emit(
            RegInst::full(
                op,
                discard_flag,
                dst,
                dst,
                0,
                u32::try_from(argc).expect("call/new argc u32"),
            ),
            scope,
        );
        if !discard {
            self.vstack.push(VirtualOp::Reg { reg: dst });
        }
    }

    pub(super) fn lower_unary(
        &mut self,
        uop: UnaryOp,
        dst_target: Option<DstTarget>,
        scope: ScopeId,
    ) {
        let val = self.vstack.pop().expect("Unary operand");
        let base_d = self.vstack.len();
        if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);
        let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
        let assign_flag = if dst_target.is_some() {
            FLAG_DST_ASSIGN_LOCAL
        } else {
            0
        };
        match val {
            VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } => {
                self.emit(
                    RegInst::full(
                        RegOp::Unary,
                        encode_unary_op(uop) | FLAG_UNARY_SRC_LOCAL | assign_flag,
                        dst,
                        slot,
                        0,
                        0,
                    ),
                    scope,
                );
            }
            other => {
                let src_reg = self.materialize_value(other, self.temp(base_d), scope);
                self.emit(
                    RegInst::full(
                        RegOp::Unary,
                        encode_unary_op(uop) | assign_flag,
                        dst,
                        src_reg,
                        0,
                        0,
                    ),
                    scope,
                );
            }
        }
        self.finish_dst_target(dst, dst_target);
    }

    pub(super) fn lower_require_object_coercible(&mut self, scope: ScopeId) {
        let len_below = self.vstack.len() - 1;
        self.prepare_effect_below(len_below, scope);
        match self.vstack.last().expect("RequireObjectCoercible operand") {
            VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } => {
                let slot = *slot;
                self.emit(
                    RegInst::full(RegOp::RequireObjectCoercible, FLAG_SRC_LOCAL, slot, 0, 0, 0),
                    scope,
                );
            }
            _ => {
                let reg = self.materialize_at(len_below, scope);
                self.emit(RegInst::op_a(RegOp::RequireObjectCoercible, reg), scope);
            }
        }
    }

    pub(super) fn lower_to_property_key_for_access(
        &mut self,
        dst_target: Option<DstTarget>,
        scope: ScopeId,
    ) {
        let val = self.vstack.pop().expect("ToPropertyKeyForAccess operand");
        let base_d = self.vstack.len();
        if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);
        let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
        let assign_flag = if dst_target.is_some() {
            FLAG_DST_ASSIGN_LOCAL
        } else {
            0
        };
        match val {
            VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } => {
                self.emit(
                    RegInst::full(
                        RegOp::ToPropertyKeyForAccess,
                        FLAG_SRC_LOCAL | assign_flag,
                        dst,
                        slot,
                        0,
                        0,
                    ),
                    scope,
                );
            }
            other => {
                let src_reg = self.materialize_value(other, self.temp(base_d), scope);
                self.emit(
                    RegInst::full(
                        RegOp::ToPropertyKeyForAccess,
                        assign_flag,
                        dst,
                        src_reg,
                        0,
                        0,
                    ),
                    scope,
                );
            }
        }
        self.finish_dst_target(dst, dst_target);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_lower_binary_global(
        &mut self,
        binop: BinaryOp,
        lhs: VirtualOp,
        rhs: VirtualOp,
        base_d: usize,
        pc: usize,
        global_scope: bool,
        is_ref: bool,
        code_slots: &[Option<Op>],
        pinned: &[bool],
        hard_barrier: &[bool],
        has_reference_event: &[bool],
        dst_target_fn: impl FnOnce(&Self) -> Option<DstTarget>,
        scope: ScopeId,
    ) -> Result<usize, (VirtualOp, VirtualOp)> {
        // `BinaryGlobal` is numeric-only (both operands must be Numbers).
        // Rejecting equality, relational, and object-membership ops avoids
        // guaranteed-miss fusions like `x === undefined` or `end < Infinity`
        // that would exit the fast segment, materialize frames, and probe
        // global properties on slow fallback.
        if !self.can_short_string_idx
            || matches!(
                binop,
                BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::StrictEq
                    | BinaryOp::StrictNe
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::In
                    | BinaryOp::Instanceof
            )
        {
            return Err((lhs, rhs));
        }
        let next_store_allowed = !is_ref
            && pc + 1 < code_slots.len()
            && !pinned[pc + 1]
            && !hard_barrier[pc + 1]
            && !has_reference_event[pc + 1];
        // Also recognize hoisted top-level `var` on LHS (`LoadLocal(slot)`) when
        // followed by a matching `StoreGlobalSloppy` / `StoreGlobalStrict` of
        // the same binding (e.g. `bitwiseAndValue = bitwiseAndValue & i`).
        let hoisted_lhs_name = if global_scope
            && next_store_allowed
            && let VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } = lhs
            && let Some(local) = self.locals.get(slot as usize)
            && local.hoisted
            && !local.parameter
            && !local.compiler_temporary
            && match code_slots[pc + 1].as_ref() {
                Some(Op::StoreGlobalSloppy {
                    slot: s,
                    name: store_name,
                }) => *s == slot as usize && store_name == &local.name,
                Some(Op::StoreGlobalStrict(store_name)) => store_name == &local.name,
                _ => false,
            } {
            Some(local.name.as_str())
        } else {
            None
        };
        let (rhs_kind, hoisted_inplace) = if hoisted_lhs_name.is_some() {
            match &rhs {
                VirtualOp::Global { .. } => (0_u8, true),
                VirtualOp::Local {
                    non_sloppy: true, ..
                } => (1_u8, true),
                VirtualOp::Const { const_idx }
                    if *const_idx <= u32::from(u16::MAX)
                        && self
                            .constants
                            .get(*const_idx as usize)
                            .is_some_and(crate::Value::is_number) =>
                {
                    (2_u8, true)
                }
                _ => return Err((lhs, rhs)),
            }
        } else {
            let global_form = match (&lhs, &rhs) {
                (VirtualOp::Global { .. }, VirtualOp::Global { .. }) => Some(0_u8),
                (
                    VirtualOp::Global { .. },
                    VirtualOp::Local {
                        non_sloppy: true, ..
                    },
                ) => Some(1_u8),
                (VirtualOp::Global { .. }, VirtualOp::Const { const_idx })
                    if *const_idx <= u32::from(u16::MAX)
                        && self
                            .constants
                            .get(*const_idx as usize)
                            .is_some_and(crate::Value::is_number) =>
                {
                    Some(2_u8)
                }
                (
                    VirtualOp::Local {
                        non_sloppy: true, ..
                    },
                    VirtualOp::Global { .. },
                ) => Some(3_u8),
                _ => None,
            };
            let Some(rk) = global_form else {
                return Err((lhs, rhs));
            };
            (rk, false)
        };
        // Check in-place global write-back: `Global(name) op rhs; StoreGlobal*(name)`
        // or top-level hoisted `Local(name) op rhs; StoreGlobal*(name)`.
        let global_store = if rhs_kind != 3 && next_store_allowed {
            let lhs_name = if let Some(name) = hoisted_lhs_name {
                Some(name)
            } else if let VirtualOp::Global { name } = &lhs {
                Some(name.as_str())
            } else {
                None
            };
            if let Some(lhs_name) = lhs_name {
                match code_slots[pc + 1].as_ref() {
                    Some(Op::StoreGlobalStrict(store_name)) if store_name == lhs_name => {
                        Some((2_u32, NO_REG))
                    }
                    Some(Op::StoreGlobalSloppy { slot, name })
                        if name == lhs_name && *slot <= u16::MAX as usize =>
                    {
                        Some((3_u32, *slot as u16))
                    }
                    Some(Op::StoreLocalOrGlobalSloppy { slot, name })
                        if !hoisted_inplace && name == lhs_name && *slot <= u16::MAX as usize =>
                    {
                        Some((4_u32, *slot as u16))
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };
        let dst_target = if global_store.is_none() {
            dst_target_fn(self)
        } else {
            None
        };
        if let Some((mode, slot)) = global_store {
            if mode >= 3 && slot != NO_REG {
                self.materialize_local_slot(slot, base_d, scope);
            }
        } else if let Some(target) = dst_target {
            self.materialize_local_slot(target.slot, base_d, scope);
        }
        self.prepare_effect_below(base_d, scope);
        let intern_lhs = |this: &mut Self, lhs: VirtualOp| -> u16 {
            let name = match lhs {
                VirtualOp::Global { name } => name,
                VirtualOp::Local { slot, .. } => this.locals[slot as usize].name.clone(),
                _ => unreachable!(),
            };
            u16::try_from(this.tables.intern_string(name)).expect("global lhs str u16")
        };
        let (b_val, c_val) = match rhs_kind {
            0 => {
                let lhs_str = intern_lhs(self, lhs);
                let VirtualOp::Global { name: rhs_name } = rhs else {
                    unreachable!();
                };
                let rhs_str =
                    u16::try_from(self.tables.intern_string(rhs_name)).expect("global rhs str u16");
                (lhs_str, rhs_str)
            }
            1 => {
                let lhs_str = intern_lhs(self, lhs);
                let VirtualOp::Local { slot, .. } = rhs else {
                    unreachable!();
                };
                (lhs_str, slot)
            }
            2 => {
                let lhs_str = intern_lhs(self, lhs);
                let VirtualOp::Const { const_idx } = rhs else {
                    unreachable!();
                };
                (lhs_str, const_idx as u16)
            }
            _ => {
                let VirtualOp::Local { slot, .. } = lhs else {
                    unreachable!();
                };
                let VirtualOp::Global { name: rhs_name } = rhs else {
                    unreachable!();
                };
                let rhs_str =
                    u16::try_from(self.tables.intern_string(rhs_name)).expect("global rhs str u16");
                (slot, rhs_str)
            }
        };
        let (dst, imm, extra) = if let Some((mode, slot)) = global_store {
            (slot, mode, 1_usize)
        } else {
            let dst = dst_target.map_or_else(|| self.temp(base_d), |t| t.slot);
            let extra = dst_target.map_or(0, |t| t.extra_ops);
            (dst, u32::from(dst_target.is_some()), extra)
        };
        self.emit(
            RegInst::full(
                RegOp::BinaryGlobal,
                encode_binary_op(binop) | (rhs_kind << 5),
                dst,
                b_val,
                c_val,
                imm,
            ),
            scope,
        );
        if global_store.is_none() {
            self.finish_dst_target(dst, dst_target);
        }
        Ok(extra)
    }
}
