//! Zero-`HeapRc` fast and cold execution paths for fused global intrinsic
//! `Math.<op>` calls encoded on `RegOp::CallResolvedGuardedMathUnary` with
//! [`FUSED_GLOBAL_MATH_BIT`] set.

use crate::{RuntimeError, Value};

use super::Vm;
use super::promoted_globals::promoted_slots_mask;
use super::unchecked::{FrameRef, to_int32_fast};
use crate::bytecode::frame_bank::{PROMOTED_GLOBALS, store_number_slot_pinned};
use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::reg_code::{
    FLAG_FUSED_MATH_ARG0_CONST, FLAG_FUSED_MATH_ARG1_CONST, FUSED_GLOBAL_MATH_CACHE_MASK,
    FUSED_GLOBAL_MATH_OP_MASK, FUSED_GLOBAL_MATH_OP_SHIFT, FusedMathOp, NO_REG, RegInst,
};

#[inline(always)]
fn eval_fused_math_unary(op: FusedMathOp, x: f64) -> f64 {
    match op {
        FusedMathOp::Abs => x.abs(),
        FusedMathOp::Sqrt => x.sqrt(),
        FusedMathOp::Floor => x.floor(),
        FusedMathOp::Ceil => x.ceil(),
        FusedMathOp::Trunc => x.trunc(),
        FusedMathOp::Round => crate::math::round_number(x),
        FusedMathOp::Sin => x.sin(),
        FusedMathOp::Cos => x.cos(),
        FusedMathOp::Tan => x.tan(),
        FusedMathOp::Exp => x.exp(),
        FusedMathOp::Log => x.ln(),
        FusedMathOp::Acos => x.acos(),
        FusedMathOp::Acosh => x.acosh(),
        FusedMathOp::Asin => x.asin(),
        FusedMathOp::Asinh => x.asinh(),
        FusedMathOp::Atan => x.atan(),
        FusedMathOp::Atanh => x.atanh(),
        FusedMathOp::Cbrt => x.cbrt(),
        FusedMathOp::Cosh => x.cosh(),
        FusedMathOp::Expm1 => x.exp_m1(),
        FusedMathOp::Log1p => x.ln_1p(),
        FusedMathOp::Log10 => x.log10(),
        FusedMathOp::Log2 => x.log2(),
        FusedMathOp::Sinh => x.sinh(),
        FusedMathOp::Tanh => x.tanh(),
        FusedMathOp::Sign => {
            if x.is_nan() || x == 0.0 {
                x
            } else if x.is_sign_negative() {
                -1.0
            } else {
                1.0
            }
        }
        FusedMathOp::Fround => f64::from(x as f32),
        FusedMathOp::Clz32 => f64::from((to_int32_fast(x) as u32).leading_zeros()),
        _ => unreachable!("unary op expected"),
    }
}

#[inline(always)]
fn eval_fused_math_binary(op: FusedMathOp, a: f64, b: f64) -> f64 {
    match op {
        FusedMathOp::Pow => crate::operations::number_exponentiate(a, b),
        FusedMathOp::Imul => f64::from(to_int32_fast(a).wrapping_mul(to_int32_fast(b))),
        FusedMathOp::Atan2 => a.atan2(b),
        FusedMathOp::Min => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a < b || (a == b && a.is_sign_negative()) {
                a
            } else {
                b
            }
        }
        FusedMathOp::Max => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a > b || (a == b && a.is_sign_positive()) {
                a
            } else {
                b
            }
        }
        _ => unreachable!("binary op expected"),
    }
}

/// Fast path for fused global `Math.<op>` calls (`imm & FUSED_GLOBAL_MATH_BIT != 0`).
/// Executes with zero `HeapRc` clones or drops when `globalThis.Math` still
/// holds this realm's pristine intrinsic `%Math%` and arguments are Numbers.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.300_fused_global_math")
)]
#[inline(never)]
pub(super) fn try_fused_global_math_in_regs<'s, 'c>(
    regs: &mut [Value],
    frame: FrameRef<'s, 'c>,
    inst: &RegInst,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let op_code = ((inst.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK) as u8;
    let Some(op) = FusedMathOp::from_code(op_code) else {
        return false;
    };
    let cache_idx = (inst.imm & FUSED_GLOBAL_MATH_CACHE_MASK) as usize;
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let tables = frame.tables();
    let cache = &tables.global_caches()[cache_idx];
    if !meta.can_fast_read_global(active, cache) {
        return false;
    }
    if (meta.header_flags() & PROMOTED_GLOBALS) != 0
        && cache.mirror_slot != NO_REG
        && usize::from(cache.mirror_slot) < 64
        && (promoted_slots_mask(active) & (1_u64 << cache.mirror_slot)) != 0
    {
        return false;
    }
    let realm = frame.realm();
    if !realm.math_pristine_is_valid()
        || !cache.matches_fast_object_addr(realm, realm.math_object_addr())
    {
        return false;
    }
    let constants = tables.constants();
    let a = if (inst.flags & FLAG_FUSED_MATH_ARG0_CONST) != 0 {
        let Some(n) = constants[usize::from(inst.b)].as_number_pinned(num_off) else {
            return false;
        };
        n
    } else {
        let slot = usize::from(inst.b);
        if !active.fast_read_slot_hot(slot) {
            return false;
        }
        let Some(n) = regs[slot].as_number_pinned(num_off) else {
            return false;
        };
        n
    };
    let result = if op.is_binary() {
        let b = if (inst.flags & FLAG_FUSED_MATH_ARG1_CONST) != 0 {
            let Some(n) = constants[usize::from(inst.c)].as_number_pinned(num_off) else {
                return false;
            };
            n
        } else {
            let slot = usize::from(inst.c);
            if !active.fast_read_slot_hot(slot) {
                return false;
            }
            let Some(n) = regs[slot].as_number_pinned(num_off) else {
                return false;
            };
            n
        };
        eval_fused_math_binary(op, a, b)
    } else {
        eval_fused_math_unary(op, a)
    };
    if (inst.flags & 0x40) == 0 {
        store_number_slot_pinned(&mut regs[usize::from(inst.a)], result, num_off);
    }
    #[cfg(test)]
    if op.is_binary() {
        crate::bytecode::vm_call_fast::record_guarded_math_binary_hit();
    } else {
        crate::bytecode::vm_call::record_guarded_math_unary_hit();
    }
    true
}

/// Phase-2 cold fallback for fused global `Math.<op>` calls: evaluates
/// `globalThis.Math` first (populating the global cache on call 1 and throwing
/// `ReferenceError` if `Math` was deleted before touching arguments), resolves
/// `Math[op]`, loads pure arguments, and dispatches the method call.
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn cold_fused_global_math(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let op_code = ((inst.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK) as u8;
    let op = FusedMathOp::from_code(op_code).expect("verified FusedMathOp");
    let cache_idx = (inst.imm & FUSED_GLOBAL_MATH_CACHE_MASK) as usize;
    let discard = (inst.flags & 0x40) != 0;
    let owner = vm.clone_current_bytecode();
    let reg_code = &owner.reg_code;
    let Some(recv) = vm.eval_load_global_value(
        &reg_code.strings[cache_idx],
        &reg_code.global_caches()[cache_idx],
    )?
    else {
        return Ok(None);
    };
    let eff_dst = if discard { NO_REG } else { inst.a };
    let constants = reg_code.insts.constants();
    let pristine_math = recv.as_object().is_some_and(|obj| {
        obj.address() == vm.realm().math_object_addr()
            && (vm.realm().math_pristine_is_valid()
                || crate::context::RealmState::revalidate_math_pristine(vm.realm(), obj))
    });
    if pristine_math {
        let arg0_opt = if (inst.flags & FLAG_FUSED_MATH_ARG0_CONST) != 0 {
            Some(constants[usize::from(inst.b)].clone())
        } else {
            vm.load_local_arg_for_call(usize::from(inst.b))?
        };
        let Some(arg0) = arg0_opt else {
            return Ok(None);
        };
        if op.is_binary() {
            let arg1_opt = if (inst.flags & FLAG_FUSED_MATH_ARG1_CONST) != 0 {
                Some(constants[usize::from(inst.c)].clone())
            } else {
                vm.load_local_arg_for_call(usize::from(inst.c))?
            };
            let Some(arg1) = arg1_opt else {
                return Ok(None);
            };
            if let (Some(a), Some(b)) = (arg0.as_number(), arg1.as_number()) {
                let result = eval_fused_math_binary(op, a, b);
                if !discard {
                    vm.write_reg(inst.a, Value::number(result));
                }
                #[cfg(test)]
                crate::bytecode::vm_call_fast::record_guarded_math_binary_hit();
                return Ok(None);
            }
            let callee_res =
                crate::property_value(recv.clone(), op.method_name(), &mut vm.context());
            let Some(callee) = vm.handle_runtime_result(callee_res)? else {
                return Ok(None);
            };
            return vm.dispatch_call_slice(eff_dst, callee, recv, &[arg0, arg1]);
        }
        if let Some(a) = arg0.as_number() {
            let result = eval_fused_math_unary(op, a);
            if !discard {
                vm.write_reg(inst.a, Value::number(result));
            }
            #[cfg(test)]
            crate::bytecode::vm_call::record_guarded_math_unary_hit();
            return Ok(None);
        }
        let callee_res = crate::property_value(recv.clone(), op.method_name(), &mut vm.context());
        let Some(callee) = vm.handle_runtime_result(callee_res)? else {
            return Ok(None);
        };
        return vm.dispatch_call_slice(eff_dst, callee, recv, &[arg0]);
    }
    let callee_res = crate::property_value(recv.clone(), op.method_name(), &mut vm.context());
    let Some(callee) = vm.handle_runtime_result(callee_res)? else {
        return Ok(None);
    };
    let arg0 = if (inst.flags & FLAG_FUSED_MATH_ARG0_CONST) != 0 {
        constants[usize::from(inst.b)].clone()
    } else {
        let Some(v) = vm.load_local_arg_for_call(usize::from(inst.b))? else {
            return Ok(None);
        };
        v
    };
    if op.is_binary() {
        let arg1 = if (inst.flags & FLAG_FUSED_MATH_ARG1_CONST) != 0 {
            constants[usize::from(inst.c)].clone()
        } else {
            let Some(v) = vm.load_local_arg_for_call(usize::from(inst.c))? else {
                return Ok(None);
            };
            v
        };
        vm.dispatch_call_slice(eff_dst, callee, recv, &[arg0, arg1])
    } else {
        vm.dispatch_call_slice(eff_dst, callee, recv, &[arg0])
    }
}
