//! Calls whose callee or arguments are not where a plain call has them.
//!
//! A bound function contributes its target, receiver and leading arguments;
//! `call`, `apply` and `Reflect.apply` make their first operands the callee and
//! the receiver, and an `apply` list is read in place. Only a list whose
//! elements are plain dense data, or the frame's own arguments while no
//! `arguments` object exists, can be read here.

use std::ops::Range;
use std::rc::Rc;

use super::Miss;
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, DIRECT_EVAL_WITH_STACK, LAZY_ARGUMENTS, PROMOTED_GLOBALS, clear_slot, store_slot,
};
use crate::bytecode::reg_code::{
    CALL_CONTIGUOUS_ARGS_TAG, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP,
    FLAG_CALL_RESOLVED_LAZY_ARGS, NO_REG,
};
use crate::bytecode::vm::promoted_globals::promoted_slots_mask;
use crate::bytecode::vm::unchecked::AfterPc;
use crate::bytecode::vm::unchecked::exec_frame::{ExecCtx, ExecFrameRef};
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_indirect::{ArgumentWindow, BoundTarget, resolve_bound};
use crate::bytecode::vm_fast_native::try_fast_native_borrowed_args_with_this;
use crate::{Function, NativeFunction, Value};

/// Most arguments a native target of a bound function is given here.
const MAX_NATIVE_ARGUMENTS: usize = 4;
const FLAG_CALL_DISCARD: u8 = 0x40;

/// Where the arguments of a call opcode are.
enum Operands {
    /// Temporaries from the given register on; the call consumes them.
    Adjacent(usize),
    /// Up to two values read from anywhere, with the temporaries to clear.
    Pair([Value; 2], [Option<usize>; 2]),
}

impl Operands {
    /// Moves the `argc` arguments to the callee's arguments from `first` on.
    #[inline(always)]
    fn stage(
        self,
        first: usize,
        argc: usize,
        registers: &mut [Value],
        window: &mut ArgumentWindow<'_>,
    ) {
        match self {
            Self::Adjacent(start) => {
                for (offset, slot) in registers[start..start + argc].iter_mut().enumerate() {
                    window.put(first + offset, std::mem::replace(slot, Value::undefined()));
                }
            }
            Self::Pair(values, temporaries) => {
                for (offset, value) in values.into_iter().take(argc).enumerate() {
                    window.put(first + offset, value);
                }
                for slot in temporaries.into_iter().flatten() {
                    clear_slot(&mut registers[slot]);
                }
            }
        }
    }
}

#[inline(always)]
fn as_bound(value: &Value) -> Option<&Function> {
    value
        .as_function()
        .filter(|function| function.bound.is_some())
}

/// `callee(...)` with the callee in a temporary before its arguments.
#[inline(never)]
pub(super) fn call_register<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let callee = usize::from(miss.inst.b);
    let argc = miss.inst.imm as usize;
    miss.call_bound_operand(callee, callee..callee + 1, argc)
}

/// `name(...)` with the callee in a local.
#[inline(never)]
pub(super) fn call_local<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    let slot = inst.b;
    let function = if let Some(value) = miss.register_local(slot) {
        as_bound(value)?.clone()
    } else {
        let function = miss.captured_local(usize::from(slot))?.into_function()?;
        function.bound.as_ref()?;
        function
    };
    miss.call_bound_binding(function, [inst.c, inst.imm as u16], inst.imm)
}

/// `name(...)` with the callee in a global binding.
#[inline(never)]
pub(super) fn call_global<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    let function = miss.bound_global(inst.imm as usize)?;
    miss.call_bound_binding(function, [inst.b, inst.c], u32::from(inst.c))
}

/// `receiver.method(...)` with a method that [`Miss::is_forwarding_method`]
/// accepts. The receiver is in `b`, the method behind it, then the arguments.
#[inline(never)]
pub(super) fn call_resolved<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let base = usize::from(miss.inst.b);
    let argc = miss.inst.imm as usize;
    let method = miss.registers().get(base + 1)?.as_function()?;
    if method.bound.is_some() {
        return miss.call_bound_operand(base + 1, base..base + 2, argc);
    }
    if !Rc::ptr_eq(method.creation_realm(), miss.realm()) {
        return None;
    }
    match method.native? {
        NativeFunction::FunctionPrototypeCall => miss.forward_call(base, argc),
        NativeFunction::FunctionPrototypeApply => miss.forward_apply(base, argc, base, 0),
        NativeFunction::ReflectApply if argc >= 3 => miss.forward_apply(base, argc, base + 2, 1),
        _ => None,
    }
}

/// `target.apply(this, arguments)` while the frame's `arguments` object does not
/// exist: the arguments come from the parameters, where a sloppy function maps
/// them, and from the raw argument tail.
#[inline(never)]
pub(super) fn apply_own_arguments<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let base = usize::from(miss.inst.b);
    let bytecode = frame.bytecode();
    if (miss.inst.flags & FLAG_CALL_RESOLVED_LAZY_ARGS) == 0
        || (miss.header().flags & (LAZY_ARGUMENTS | CLEAN_SIMPLE | DIRECT_EVAL_WITH_STACK))
            != (LAZY_ARGUMENTS | CLEAN_SIMPLE)
        || miss.active().has_binding_scope()
        || bytecode.binding_plan.arguments_slot != Some(usize::from(miss.inst.c))
    {
        return None;
    }
    let registers = miss.registers();
    let [target, apply, receiver] = registers.get(base..base + 3)? else {
        return None;
    };
    let apply = apply.as_function()?;
    if apply.native != Some(NativeFunction::FunctionPrototypeApply)
        || apply.bound.is_some()
        || !Rc::ptr_eq(apply.creation_realm(), miss.realm())
    {
        return None;
    }
    let argc = registers.len() - usize::from(bytecode.reg_code.num_registers);
    let target = target.as_function()?;
    let call = miss.admit(target, receiver, argc)?;
    let target = target.clone();
    crate::diagnostics::count!(native_calls);
    let mapped = !bytecode.is_strict();
    let dst = miss.call_dst();
    let mut callee = miss.open(target, call);
    let (registers, mut window) = callee.parts();
    window.copy_own_arguments(registers, 0, bytecode, mapped, argc);
    registers[base..base + 3].iter_mut().for_each(clear_slot);
    Some(callee.enter(dst))
}

impl<'s, 'c> Miss<'_, 's, 'c> {
    #[inline(always)]
    fn call_dst(&self) -> u16 {
        if (self.inst.flags & FLAG_CALL_DISCARD) != 0 {
            NO_REG
        } else {
            self.inst.a
        }
    }

    /// Whether the method of a `CallResolved` opcode is a bound function or a
    /// native that calls one of its operands.
    #[inline(always)]
    pub(super) fn is_forwarding_method(&self) -> bool {
        self.registers()
            .get(usize::from(self.inst.b) + 1)
            .and_then(Value::as_function)
            .is_some_and(|method| {
                method.bound.is_some()
                    || matches!(
                        method.native,
                        Some(
                            NativeFunction::FunctionPrototypeCall
                                | NativeFunction::FunctionPrototypeApply
                                | NativeFunction::ReflectApply
                        )
                    )
            })
    }

    /// The bound function in the global binding of cache `index`.
    #[inline(always)]
    fn bound_global(&self, index: usize) -> Option<Function> {
        let cache = self.code().global_caches.get(index)?;
        let active = self.active();
        if !self.meta().can_fast_read_global(active, cache) {
            return None;
        }
        let mirror = cache.mirror_slot;
        if (self.header().flags & PROMOTED_GLOBALS) != 0
            && mirror < 64
            && (promoted_slots_mask(active) & (1_u64 << mirror)) != 0
        {
            return as_bound(self.registers().get(usize::from(mirror))?).cloned();
        }
        let mut value = Value::undefined();
        if !cache.try_load_into(self.realm(), &mut value) {
            return None;
        }
        let function = value.into_function()?;
        function.bound.is_some().then_some(function)
    }

    /// Calls the bound function in register `callee` with the `argc` arguments
    /// behind `consumed`, the operands that are no arguments.
    #[inline(always)]
    fn call_bound_operand(
        self,
        callee: usize,
        consumed: Range<usize>,
        argc: usize,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let start = consumed.end;
        let registers = self.registers().get(..start + argc)?;
        let bound = as_bound(&registers[callee])?;
        let BoundTarget {
            target,
            this_value,
            count,
        } = resolve_bound(bound)?;
        if target.native_entry.is_some() {
            let bound = bound.clone();
            return self.call_bound_native(&bound, Operands::Adjacent(start), argc, consumed);
        }
        let call = self.admit(target, this_value, count + argc)?;
        let target = target.clone();
        let dst = self.call_dst();
        let mut entering = self.open(target, call);
        let (registers, mut window) = entering.parts();
        let bound = std::mem::replace(&mut registers[callee], Value::undefined());
        registers[consumed].iter_mut().for_each(clear_slot);
        if count > 0
            && let Some(bound) = bound.as_function()
        {
            window.put_bound(bound, count);
        }
        drop(bound);
        Operands::Adjacent(start).stage(count, argc, registers, &mut window);
        Some(entering.enter(dst))
    }

    /// Calls the bound function `bound` of a binding. The arguments are in
    /// `slots`, or `contiguous` of them are adjacent from the first slot on.
    #[inline(always)]
    fn call_bound_binding(
        self,
        bound: Function,
        slots: [u16; 2],
        contiguous: u32,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let flags = self.inst.flags;
        let (operands, argc) = if (flags & 0x03) == CALL_CONTIGUOUS_ARGS_TAG {
            let (start, argc) = (usize::from(slots[0]), contiguous as usize);
            self.registers().get(start..start + argc)?;
            (Operands::Adjacent(start), argc)
        } else {
            let argc = usize::from(flags & 0x03);
            let mut values = [Value::undefined(), Value::undefined()];
            let mut temporaries = [None; 2];
            for index in 0..argc.min(2) {
                let slot = slots[index];
                let temporary = [FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP][index];
                values[index] = if (flags & temporary) != 0 {
                    temporaries[index] = Some(usize::from(slot));
                    clone_local_value(self.registers().get(usize::from(slot))?)
                } else {
                    self.local(slot)?
                };
            }
            (Operands::Pair(values, temporaries), argc)
        };
        let BoundTarget {
            target,
            this_value,
            count,
        } = resolve_bound(&bound)?;
        if target.native_entry.is_some() {
            return self.call_bound_native(&bound, operands, argc, 0..0);
        }
        let call = self.admit(target, this_value, count + argc)?;
        let target = target.clone();
        let dst = self.call_dst();
        let mut entering = self.open(target, call);
        let (registers, mut window) = entering.parts();
        if count > 0 {
            window.put_bound(&bound, count);
        }
        operands.stage(count, argc, registers, &mut window);
        Some(entering.enter(dst))
    }

    /// Calls `bound`, which ends in a native function, if that function is one
    /// that runs in place.
    #[inline(never)]
    fn call_bound_native(
        mut self,
        bound: &Function,
        operands: Operands,
        argc: usize,
        consumed: Range<usize>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        const SLOTS: [u16; MAX_NATIVE_ARGUMENTS] = [0, 1, 2, 3];
        let BoundTarget {
            target,
            this_value,
            count,
        } = resolve_bound(bound)?;
        let total = count + argc;
        if total > MAX_NATIVE_ARGUMENTS {
            return None;
        }
        let mut values = [const { Value::undefined() }; MAX_NATIVE_ARGUMENTS];
        let mut window = ArgumentWindow::new(&mut values, &SLOTS[..total], None);
        window.put_bound(bound, count);
        match &operands {
            Operands::Adjacent(start) => {
                window.copy(count, self.registers().get(*start..*start + argc)?);
            }
            Operands::Pair(values, _) => window.copy(count, values.get(..argc)?),
        }
        let result = try_fast_native_borrowed_args_with_this(
            self.realm(),
            target,
            this_value,
            &mut values[..total],
        )?;
        let dst = self.call_dst();
        let registers = self.registers_mut();
        match operands {
            Operands::Adjacent(start) => {
                registers[start..start + argc]
                    .iter_mut()
                    .for_each(clear_slot);
            }
            Operands::Pair(_, temporaries) => {
                for slot in temporaries.into_iter().flatten() {
                    clear_slot(&mut registers[slot]);
                }
            }
        }
        registers[consumed].iter_mut().for_each(clear_slot);
        if dst != NO_REG {
            store_slot(&mut registers[usize::from(dst)], result);
        }
        Some(self.finish())
    }

    /// `target.call(this, ...)`.
    #[inline(always)]
    fn forward_call(self, base: usize, argc: usize) -> Option<ExecFrameRef<'s, 'c>> {
        let registers = self.registers().get(..base + 2 + argc)?;
        let target = registers[base].as_function()?;
        let consumed = base..base + 2 + argc.min(1);
        let start = consumed.end;
        let argc = argc.saturating_sub(1);
        if target.bound.is_some() {
            let entered = self.call_bound_operand(base, consumed, argc)?;
            crate::diagnostics::count!(native_calls);
            return Some(entered);
        }
        let receiver = if start > base + 2 {
            &registers[base + 2]
        } else {
            const { &Value::undefined() }
        };
        let call = self.admit(target, receiver, argc)?;
        let target = target.clone();
        crate::diagnostics::count!(native_calls);
        let dst = self.call_dst();
        let mut entering = self.open(target, call);
        let (registers, mut window) = entering.parts();
        registers[consumed].iter_mut().for_each(clear_slot);
        Operands::Adjacent(start).stage(0, argc, registers, &mut window);
        Some(entering.enter(dst))
    }

    /// `target.apply(this, list)` and `Reflect.apply(target, this, list)`:
    /// `target` is in a register, `this` is argument `this_index` and `list`
    /// the one after it.
    #[inline(always)]
    fn forward_apply(
        self,
        base: usize,
        argc: usize,
        target: usize,
        this_index: usize,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let undefined = const { &Value::undefined() };
        let end = base + 2 + argc;
        let registers = self.registers().get(..end)?;
        let target = registers[target].as_function()?;
        let argument = |index: usize| registers.get(base + 2 + index).unwrap_or(undefined);
        let list = argument(this_index + 1);
        let count = if let Some(array) = list.as_array() {
            array.with_plain_dense_elements(<[Value]>::len)?
        } else if list.is_nullish() && this_index == 0 {
            0
        } else {
            return None;
        };
        let call = self.admit(target, argument(this_index), count)?;
        let target = target.clone();
        crate::diagnostics::count!(native_calls);
        let dst = self.call_dst();
        let mut entering = self.open(target, call);
        let (registers, mut window) = entering.parts();
        if let Some(array) = registers[..end]
            .get(base + 3 + this_index)
            .and_then(Value::as_array)
        {
            let read = array.with_plain_dense_elements(|values| window.copy(0, values));
            debug_assert!(read.is_some(), "staging runs no user code");
        }
        registers[base..end].iter_mut().for_each(clear_slot);
        Some(entering.enter(dst))
    }
}
