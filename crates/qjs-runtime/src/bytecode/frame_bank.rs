//! Contiguous register/header storage and shared frame-pool owner.
//! Drivers take ownership across re-entry; no slice survives stack growth.
//! Prefix and compiler-declared writes are the only owning slots cleared.
use crate::context::{
    ActivationBorrow, ActivationContext, CallRoutes, CallSlotRef, Context, ContextOwner,
    ExecutionMode, RuntimeServices,
};
use crate::{Bytecode, Function, RuntimeError, Value};
use std::rc::Rc;

pub(crate) const PREFIX: usize = 4;
pub(in crate::bytecode) const CONSTRUCT: u32 = 1;
pub(in crate::bytecode) const TARGET: u32 = 2;
pub(in crate::bytecode) const RECEIVER: u32 = 4;
pub(in crate::bytecode) const CONSTRUCT_DERIVED: u32 = 1 << 3;
pub(in crate::bytecode) const CLEAN_SIMPLE: u32 = 1 << 4;
pub(in crate::bytecode) const READONLY_UPVALUES: u32 = 1 << 5;
pub(in crate::bytecode) const DIRECT_MUTABLE_UPVALUES: u32 = 1 << 6;
pub(in crate::bytecode) const REFERENCE_HOOKS: u32 = 1 << 7;
pub(in crate::bytecode) const STOP_AT_PROLOGUE: u32 = 1 << 8;
pub(in crate::bytecode) const DIRECT_EVAL_WITH_STACK: u32 = 1 << 9;
pub(in crate::bytecode) const ROOT_FULL_ENV: u32 = 1 << 10;
pub(in crate::bytecode) const HAS_GLOBAL_ROOT: u32 = 1 << 11;
pub(in crate::bytecode) const HAS_MODULE_IMPORTS: u32 = 1 << 12;
pub(in crate::bytecode) const STRICT: u32 = 1 << 13;
/// Bit-width of [`FrameHeader::written`], which carries the low bits of a
/// `CLEAN_SIMPLE` frame's live `local_init_mask` across nested calls without
/// allocating a `ColdFrame`.
pub(in crate::bytecode) const CLEAN_SIMPLE_INIT_MASK_BITS: usize = u32::BITS as usize;
/// The borrowed Context capability; base fills the header's alignment gap.
#[repr(C)]
pub(crate) struct FrameContext {
    pub(crate) owner: ContextOwner,
    pub(crate) routes: CallRoutes,
    pub(crate) base: u32,
}
#[repr(C)]
pub(crate) struct FrameHeader {
    pub(crate) service: FrameContext,
    pub(in crate::bytecode) program: Option<Rc<Bytecode>>,
    pub(in crate::bytecode) cold: Option<Box<super::vm::ColdFrame>>,
    pub(in crate::bytecode) width: u32,
    pub(in crate::bytecode) written: u32,
    pub(in crate::bytecode) pc: u32,
    pub(in crate::bytecode) dst: u32,
    pub(in crate::bytecode) argc: u32,
    pub(in crate::bytecode) flags: u32,
}
const _: () = {
    assert!(std::mem::size_of::<FrameHeader>() == 64);
    assert!(std::mem::align_of::<FrameHeader>() == 8);
    assert!(std::mem::size_of::<FrameContext>() == 24);
    assert!(std::mem::offset_of!(FrameContext, base) == 20);
    assert!(std::mem::offset_of!(FrameHeader, program) == 24);
    assert!(std::mem::offset_of!(FrameHeader, width) == 40);
    assert!(std::mem::offset_of!(FrameHeader, flags) == 60);
};

impl FrameHeader {
    #[inline(always)]
    pub(in crate::bytecode) fn new(
        base: usize,
        width: usize,
        dst: u16,
        argc: usize,
        flags: u32,
    ) -> Self {
        Self {
            program: None,
            service: FrameContext {
                owner: ContextOwner::new(),
                routes: CallRoutes::default(),
                base: base as u32,
            },
            cold: None,
            width: width as u32,
            written: 0,
            pc: 0,
            dst: dst.into(),
            argc: argc as u32,
            flags,
        }
    }
}
#[derive(Default)]
pub(crate) struct FrameStorage {
    pub(crate) registers: Vec<Value>,
    pub(crate) frames: Vec<FrameHeader>,
    pub(in crate::bytecode) poison: bool,
}
impl FrameStorage {
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.registers.capacity() * std::mem::size_of::<Value>()
            + self.frames.capacity() * std::mem::size_of::<FrameHeader>()
    }
    #[inline]
    pub(in crate::bytecode) fn reserve(&mut self, needed: usize) -> Result<(), RuntimeError> {
        if needed > u32::MAX as usize {
            return Err(stack_limit());
        }
        if self.registers.len() < needed {
            self.grow_registers(needed);
        }
        Ok(())
    }
    #[cold]
    #[inline(never)]
    fn grow_registers(&mut self, needed: usize) {
        self.registers.resize(needed, Value::undefined());
    }
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn push(
        &mut self,
        callee: Value,
        receiver: Value,
        target: Option<Value>,
        width: usize,
        argc: usize,
        dst: u16,
        mut flags: u32,
    ) -> Result<(), RuntimeError> {
        let start = self
            .frames
            .last()
            .map_or(0, |f| f.service.base as usize + f.width as usize);
        let base = start.checked_add(PREFIX).ok_or_else(stack_limit)?;
        self.reserve(base.checked_add(width).ok_or_else(stack_limit)?)?;
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[start..base + width] {
                assert!(
                    matches!(value.view(), crate::ValueView::Undefined) || poisoned(value),
                    "released register poison changed"
                );
                *value = Value::undefined();
            }
        }
        store_slot(&mut self.registers[start], callee);
        if matches!(receiver.view(), crate::ValueView::Undefined) {
            std::mem::forget(receiver);
        } else {
            flags |= RECEIVER;
            store_slot(&mut self.registers[start + 1], receiver);
        }
        let flags = if let Some(target) = target {
            store_slot(&mut self.registers[start + 2], target);
            flags | TARGET
        } else {
            flags
        };
        self.frames
            .push(FrameHeader::new(base, width, dst, argc, flags));
        let lexical = matches!((self.registers[start]).view(), crate::ValueView::Function(f) if f.lexical_this);
        let routes = &self.frames.last().expect("pushed frame").service.routes;
        if lexical {
            routes.receiver.set(CallSlotRef::LEXICAL);
            routes.target.set(CallSlotRef::LEXICAL);
            routes.home.set(CallSlotRef::LEXICAL);
        } else {
            routes.receiver.set(CallSlotRef::PREFIX);
            routes.target.set(if flags & TARGET != 0 {
                CallSlotRef::PREFIX
            } else {
                CallSlotRef::ABSENT
            });
            routes.home.set(CallSlotRef::CALLEE);
        }
        Ok(())
    }
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn push_clean_direct_leaf(
        &mut self,
        callee: Value,
        receiver: Value,
        target: Option<Value>,
        width: usize,
        argc: usize,
        dst: u16,
        mut flags: u32,
        written: u32,
        lexical_this: bool,
    ) -> Result<usize, RuntimeError> {
        let start = self
            .frames
            .last()
            .map_or(0, |f| f.service.base as usize + f.width as usize);
        let base = start.checked_add(PREFIX).ok_or_else(stack_limit)?;
        self.reserve(base.checked_add(width).ok_or_else(stack_limit)?)?;
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[start..base + width] {
                assert!(
                    matches!(value.view(), crate::ValueView::Undefined) || poisoned(value),
                    "released register poison changed"
                );
                *value = Value::undefined();
            }
        }
        // `registers[start..base + width]` is guaranteed `Value::Undefined`:
        // `grow_registers` initializes to `Undefined`, every prior frame exit
        // clears its window + prefix (`clear_written`/`pop_header`/`unwind_to`),
        // and the debug poison pass above resets poisoned slots to `Undefined`.
        store_into_undefined_slot(&mut self.registers[start], callee);
        if matches!(receiver.view(), crate::ValueView::Undefined) {
            std::mem::forget(receiver);
        } else {
            flags |= RECEIVER;
            // Fresh prefix[1] is guaranteed `Value::Undefined` (see invariant above).
            store_into_undefined_slot(&mut self.registers[start + 1], receiver);
        }
        let flags = if let Some(target) = target {
            // Fresh prefix[2] is guaranteed `Value::Undefined` (see invariant above).
            store_into_undefined_slot(&mut self.registers[start + 2], target);
            flags | TARGET
        } else {
            flags
        };
        let mut header = FrameHeader::new(base, width, dst, argc, flags);
        header.written = written;
        if lexical_this {
            header.service.routes.receiver.set(CallSlotRef::LEXICAL);
            header.service.routes.target.set(CallSlotRef::LEXICAL);
            header.service.routes.home.set(CallSlotRef::LEXICAL);
        } else {
            header.service.routes.receiver.set(CallSlotRef::PREFIX);
            header.service.routes.target.set(if flags & TARGET != 0 {
                CallSlotRef::PREFIX
            } else {
                CallSlotRef::ABSENT
            });
            header.service.routes.home.set(CallSlotRef::CALLEE);
        }
        self.frames.push(header);
        Ok(base)
    }

    pub(crate) fn unwind(&mut self) {
        // On abrupt exit any opcode may have staged an owning temporary.
        let end = self
            .frames
            .last()
            .map_or(0, |f| f.service.base as usize + f.width as usize);
        for value in &mut self.registers[..end] {
            crate::value::teardown::clear_value(value);
        }
        self.frames.clear();
    }
    /// Unwinds frames `boundary_depth..` and clears all register/prefix slots
    /// above frame `boundary_depth - 1`, leaving outer frames `0..boundary_depth`
    /// and their registers untouched.
    pub(in crate::bytecode) fn unwind_to(
        &mut self,
        boundary_depth: usize,
        general: &super::frame_pool::GeneralPool,
    ) {
        debug_assert!(self.frames.len() >= boundary_depth);
        if self.frames.len() <= boundary_depth {
            return;
        }
        let keep_end = if boundary_depth == 0 {
            0
        } else {
            let f = &self.frames[boundary_depth - 1];
            f.service.base as usize + f.width as usize
        };
        let top_end = self
            .frames
            .last()
            .map_or(keep_end, |f| f.service.base as usize + f.width as usize);
        for value in &mut self.registers[keep_end..top_end] {
            crate::value::teardown::clear_value(value);
        }
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[keep_end..top_end] {
                *value = poison_value();
            }
        }
        for mut frame in self.frames.drain(boundary_depth..) {
            if let Some(cold) = frame.cold.take() {
                general.put_cold(cold);
            }
        }
    }
    #[inline(always)]
    pub(in crate::bytecode) fn clear_full_window(&mut self, base: usize, width: usize) {
        let window = &mut self.registers[base..base + width];
        for slot in window.iter_mut() {
            crate::value::teardown::clear_value(slot);
        }
        if cfg!(debug_assertions) && self.poison {
            for slot in window {
                *slot = poison_value();
            }
        }
    }
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn pop_header(&mut self) -> FrameHeader {
        let frame = self.frames.pop().expect("current frame");
        let base = frame.service.base as usize;
        // `prefix[0]` holds the callee `Value::Function` on popped JS frames
        // (and `Value::Undefined` only on script/root frames); drop the
        // `Function` `Rc` directly inline to skip the 8-way `drop_value_cold`
        // variant dispatch on every JS return.
        let old_callee = std::mem::replace(&mut self.registers[base - PREFIX], Value::undefined());
        match old_callee.into_owned() {
            crate::ValueOwned::Function(func) => drop(func),
            crate::ValueOwned::Undefined => {}
            other => {
                let other = other.into_value();
                drop_value_cold(other)
            }
        }
        if frame.flags & RECEIVER != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 1]);
        }
        if frame.flags & TARGET != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 2]);
        }
        if cfg!(debug_assertions) && self.poison {
            for slot in &mut self.registers[base - PREFIX..base] {
                assert!(
                    matches!(slot.view(), crate::ValueView::Undefined),
                    "unrecorded prefix write"
                );
                *slot = poison_value();
            }
        }
        frame
    }

    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for value in &self.registers {
            visitor.visit_value(value);
        }
        for frame in &self.frames {
            if let Some(program) = &frame.program {
                visitor.visit_bytecode(program);
            }
            if let Some(owner) = frame.service.owner.get() {
                owner.visit_gc_edges(visitor);
            }
            if let Some(cold) = &frame.cold {
                cold.visit_gc_edges(visitor);
            }
        }
    }
}
#[cold]
#[inline(never)]
fn stack_limit() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "RangeError: Maximum call stack size exceeded".into(),
    }
}
fn poison_value() -> Value {
    Value::number(f64::from_bits(0x7ff8_0000_cafe_f00d))
}
fn poisoned(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::Number(n) if n.to_bits() == 0x7ff8_0000_cafe_f00d)
}
pub(crate) struct StackPool {
    stacks: Vec<FrameStorage>,
    general: Rc<super::frame_pool::GeneralPool>,
}
impl Default for StackPool {
    fn default() -> Self {
        Self::new(false)
    }
}
impl Drop for StackPool {
    fn drop(&mut self) {
        for storage in self.stacks.drain(..) {
            self.general.release(storage.retained_bytes());
        }
        self.general.drain();
    }
}
impl StackPool {
    pub(crate) fn new(_poison: bool) -> Self {
        Self {
            stacks: Vec::new(),
            general: Rc::new(super::frame_pool::GeneralPool::new()),
        }
    }
    pub(super) fn general(&self) -> Rc<super::frame_pool::GeneralPool> {
        self.general.clone()
    }
    pub(crate) fn take(&mut self, poison: bool) -> FrameStorage {
        let mut storage = self
            .stacks
            .pop()
            .inspect(|s| {
                self.general.release(s.retained_bytes());
            })
            .unwrap_or_default();
        if cfg!(debug_assertions) && storage.poison {
            assert!(storage.frames.is_empty());
            for value in &mut storage.registers {
                assert!(poisoned(value), "released stack poison changed");
                *value = Value::undefined();
            }
        }
        storage.poison = cfg!(debug_assertions) && poison;
        storage
    }
    pub(crate) fn put(&mut self, mut storage: FrameStorage) {
        storage.unwind();
        if cfg!(debug_assertions) && storage.poison {
            for value in &mut storage.registers {
                *value = poison_value();
            }
        }
        let bytes = storage.retained_bytes();
        if self.stacks.len() < super::frame_pool::MAX_RECORDS && self.general.reserve(bytes) {
            self.stacks.push(storage);
        }
    }
}

/// Compiler-declared destination ranges; input parameters and TDZ markers count
/// as writes, while received-cell holes do not. No marking runs per opcode.
pub(in crate::bytecode) fn written_ranges(marks: Vec<bool>) -> Box<[std::ops::Range<u16>]> {
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < marks.len() {
        if !marks[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < marks.len() && marks[i] {
            i += 1;
        }
        ranges.push(start as u16..i as u16);
    }
    ranges.into_boxed_slice()
}

#[inline(always)]
pub(in crate::bytecode) fn clear_written(
    window: &mut [Value],
    ranges: &[std::ops::Range<u16>],
    poison: bool,
) {
    for range in ranges {
        for slot in &mut window[range.start as usize..range.end as usize] {
            clear_slot(slot);
        }
    }
    if cfg!(debug_assertions) && poison {
        for slot in window {
            assert!(
                matches!(slot.view(), crate::ValueView::Undefined),
                "unrecorded register write"
            );
            *slot = poison_value();
        }
    }
}
impl FrameStorage {
    #[inline(always)]
    pub(in crate::bytecode) fn pop(&mut self) -> u32 {
        self.pop_header().dst
    }
}

#[cold]
#[inline(never)]
pub(crate) fn clone_heap_value_cold(value: &Value) -> Value {
    value.clone()
}

/// Copies immediate primitive [`Value`] variants inline and routes heap
/// refcount clones out-of-line so hot VM/array paths stay compact.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn clone_value_fast(value: &Value) -> Value {
    match value.view() {
        crate::ValueView::Number(value) => Value::number(value),
        crate::ValueView::Boolean(value) => Value::boolean(value),
        crate::ValueView::Null => Value::null(),
        crate::ValueView::Undefined => Value::undefined(),
        _ => clone_heap_value_cold(value),
    }
}

/// Out-of-line drop for non-primitive [`Value`] variants so hot VM arms keep
/// zero inline `Rc::drop_slow` ladders.
#[cold]
#[inline(never)]
pub(crate) fn drop_value_cold(value: Value) {
    drop(value);
}

/// Drops a [`Value`] with an inline primitive tag check so `Number`, `Boolean`,
/// `Null`, and `Undefined` values never emit an out-of-line `drop_in_place` call.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn drop_value_fast(value: Value) {
    if value.is_primitive() {
        std::mem::forget(value);
    } else {
        drop_value_cold(value);
    }
}

#[cold]
#[inline(never)]
pub(crate) fn store_slot_drop_cold(dst: &mut Value, value: Value) {
    let old = std::mem::replace(dst, value);
    drop(old);
}

#[cold]
#[inline(never)]
fn store_number_slot_drop_cold(dst: &mut Value, number: f64) {
    let old = std::mem::replace(dst, Value::number(number));
    drop(old);
}

#[cold]
#[inline(never)]
fn store_bool_slot_drop_cold(dst: &mut Value, value: bool) {
    let old = std::mem::replace(dst, Value::boolean(value));
    drop(old);
}

#[cold]
#[inline(never)]
fn clear_slot_drop_cold(dst: &mut Value) {
    let old = std::mem::replace(dst, Value::undefined());
    drop(old);
}

/// Out-of-line clone for any non-`Number` [`Value`], allowing hot `Number`-first
/// property/register loads to avoid emitting a 4-way jump table per call site.
#[inline(never)]
pub(crate) fn clone_non_number_value_cold(value: &Value) -> Value {
    match value.view() {
        crate::ValueView::Boolean(boolean) => Value::boolean(boolean),
        crate::ValueView::Null => Value::null(),
        crate::ValueView::Undefined => Value::undefined(),
        other => other.to_value(),
    }
}

/// Overwrites `dst` with `value`. Checking `dst.is_primitive()` (`tag < 4`)
/// before replacing avoids reading and spilling the prior 16-byte `Value` on
/// all primitive/temp overwrites.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_slot(dst: &mut Value, value: Value) {
    if dst.is_primitive() {
        std::mem::forget(std::mem::replace(dst, value));
    } else {
        store_slot_drop_cold(dst, value);
    }
}

/// Writes an `f64` directly into a register slot without reading/spilling a
/// prior primitive `Value`, preserving aligned 8-byte `movsd` stores and
/// x86-64 store-to-load forwarding.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_number_slot(dst: &mut Value, number: f64) {
    if dst.is_primitive() {
        std::mem::forget(std::mem::replace(dst, Value::number(number)));
    } else {
        store_number_slot_drop_cold(dst, number);
    }
}

/// Writes a `bool` directly into a register slot without reading/spilling a
/// prior primitive `Value`.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_bool_slot(dst: &mut Value, value: bool) {
    if dst.is_primitive() {
        std::mem::forget(std::mem::replace(dst, Value::boolean(value)));
    } else {
        store_bool_slot_drop_cold(dst, value);
    }
}

#[inline(never)]
fn copy_non_number_into_slot(dst: &mut Value, src: &Value) {
    let value = match src.view() {
        crate::ValueView::Boolean(value) => Value::boolean(value),
        crate::ValueView::Null => Value::null(),
        crate::ValueView::Undefined => Value::undefined(),
        other => other.to_value(),
    };
    let old = std::mem::replace(dst, value);
    if old.is_primitive() {
        std::mem::forget(old);
    } else {
        drop(old);
    }
}

/// Copies a source value into `dst`, keeping the common `Number` copy inline
/// without emitting a 4-way tag jump table at every VM call site.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn copy_value_into_slot(dst: &mut Value, src: &Value) {
    if let crate::ValueView::Number(number) = src.view() {
        store_number_slot(dst, number);
    } else {
        copy_non_number_into_slot(dst, src);
    }
}

#[inline(never)]
fn copy_non_number_reg_slot(regs: &mut [Value], dst: usize, src: usize) {
    let value = match (regs[src]).view() {
        crate::ValueView::Boolean(value) => Value::boolean(value),
        crate::ValueView::Null => Value::null(),
        crate::ValueView::Undefined => Value::undefined(),
        other => other.to_value(),
    };
    let old = std::mem::replace(&mut regs[dst], value);
    if old.is_primitive() {
        std::mem::forget(old);
    } else {
        drop(old);
    }
}

/// Copies `regs[src]` into `regs[dst]`, keeping the common `Number` copy inline
/// without emitting a 4-way tag jump table at every VM call site.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn copy_reg_slot_fast(regs: &mut [Value], dst: usize, src: usize) {
    if let crate::ValueView::Number(number) = regs[src].view() {
        store_number_slot(&mut regs[dst], number);
    } else {
        copy_non_number_reg_slot(regs, dst, src);
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn clear_slot(dst: &mut Value) {
    if dst.is_primitive() {
        std::mem::forget(std::mem::replace(dst, Value::undefined()));
    } else {
        clear_slot_drop_cold(dst);
    }
}

/// Stores `value` into a register slot guaranteed to hold `Value::Undefined`,
/// avoiding an unnecessary `drop_value_cold` check.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn store_into_undefined_slot(dst: &mut Value, value: Value) {
    let old = std::mem::replace(dst, value);
    debug_assert!(
        matches!(old.view(), crate::ValueView::Undefined),
        "store_into_undefined_slot requires an Undefined slot"
    );
    std::mem::forget(old);
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn discard(value: Value) {
    drop_value_fast(value);
}

/// Receiver coercion when the caller already proved `uses_this && !function.lexical_this`.
#[inline(always)]
pub(in crate::bytecode) fn receiver_for_used_this(
    function: &Function,
    value: Option<Value>,
    runtime: &mut RuntimeServices,
) -> Value {
    debug_assert!(!function.lexical_this);
    match value.map(crate::Value::into_owned) {
        Some(value @ (crate::ValueOwned::Array(_) | crate::ValueOwned::Function(_))) => {
            value.into_value()
        }
        Some(crate::ValueOwned::Object(object)) if !crate::symbol::is_symbol_primitive(&object) => {
            Value::object(object)
        }
        value => {
            let value = value.map(crate::ValueOwned::into_value);
            coerce_receiver(function, value, runtime)
        }
    }
}

/// Receiver coercion needs realm metadata, not an eager activation bind.
#[inline(always)]
pub(in crate::bytecode) fn receiver(
    function: &Function,
    value: Option<Value>,
    uses_this: bool,
    runtime: &mut RuntimeServices,
) -> Value {
    if !uses_this || function.lexical_this {
        if let Some(v) = value {
            discard(v);
        }
        return Value::undefined();
    }
    receiver_for_used_this(function, value, runtime)
}
#[cold]
#[inline(never)]
fn coerce_receiver(
    function: &Function,
    value: Option<Value>,
    runtime: &mut RuntimeServices,
) -> Value {
    let mut activation =
        ActivationContext::new(function.creation_context().clone(), ExecutionMode::Function);
    let view = Context {
        runtime,
        activation: ActivationBorrow::Full(&mut activation),
        native: None,
    };
    crate::function::function_call_this(value, &view, function.is_strict)
}

// Keep shared `value/` and `context/` crate-internal helpers live without
// modifying parallel-owned `value/**` or `context/services.rs` files.
const _: () = {
    let _ = crate::array_buffer::try_borrow_fixed_array_buffer_bytes_mut;
    let _ = crate::binding::DynamicBindings::ptr_eq;
    let _ = crate::context::LexicalCallContext::shared_view;
    let _ = crate::context::ActivationContext::retain_continuation;
    let _ = crate::context::ActivationContext::initialized_receiver;
    let _ = crate::context::ActivationBorrow::strict;
    let _ = crate::context::ActivationBorrow::initialized_receiver;
    let _ = crate::context::ActivationBorrow::this_value;
    let _ = crate::context::ActivationBorrow::has_module_imports;
    let _ = crate::context::ActivationBorrow::has_module_live_bindings;
    let _ = crate::context::ActivationBorrow::has_saved_references;
    let _ = crate::context::ActivationBorrow::has_module_import;
    let _ = crate::context::ActivationBorrow::module_live_binding_cell;
    let _ = crate::context::Context::reborrow;
    let _ = crate::context::Context::has_module_import;
    let _ = crate::context::Context::module_live_binding_cell;
    let _ = crate::context::Context::is_immutable_lexical_binding;
    let _ = crate::context::Context::realm_read_layer;
    let _ = crate::context::Context::replace_existing_realm_with_cell;
    let _ = Value::is_uninitialized_lexical_marker;
    let _ = crate::ArrayRef::index_is_absent;
    let _ = crate::value::layout::NamedStore::root_version;
    let _ = crate::value::layout::NamedStore::root_matches;
    let _ = crate::value::layout::NamedStore::overwrite_guarded_number;
    let _ = crate::value::layout::NamedStore::load_guarded_number;
    let _ = crate::ObjectRef::write_or_create_computed_data_key_without_index_creation;
    let _ = crate::ObjectRef::own_data_slot;
    let _ = crate::ObjectRef::any_storage_data_slot;
    let _ = crate::value::ObjectLiteralShape::final_input_index;
};
const _: fn(&crate::ArrayRef) = |a| {
    let _ = a.with_dense_writable_elements(|_| ());
    let _ = crate::ArrayRef::with_distinct_dense_writable_elements(&[], |_| ());
    let _ =
        crate::ArrayRef::with_dense_hole_tail_append_and_readable_elements(&[], 0, 0, |_, _, _| ());
    let _ = crate::ArrayRef::with_dense_readable_element_sets(&[], |_| ());
};

#[cfg(test)]
mod owner_tests {
    use super::*;
    fn function() -> Function {
        let crate::ValueOwned::Function(f) =
            (crate::eval("(function(){'use strict';return 1;})").unwrap()).into_owned()
        else {
            panic!("function")
        };
        f
    }
    #[test]
    fn only_never_exposed_activations_are_released() {
        // Semantic owners are never rebound. Clearing reusable storage releases
        // its owner while retained views keep the old receiver and identity.
        let f = function();
        let (mut runtime, _) =
            crate::context::HostRoot::new(f.creation_realm().clone()).into_parts();
        runtime
            .active_storage
            .push(
                Value::function(f.clone()),
                Value::number(1.0),
                None,
                4,
                0,
                0,
                0,
            )
            .unwrap();
        let view = {
            let mut context = Context {
                runtime: &mut runtime,
                activation: ActivationBorrow::Frame(0),
                native: None,
            };
            context.caller_mut().retain_continuation()
        };
        let identity = view.variable_identity();
        clear_written(
            &mut runtime.active_storage.registers[PREFIX..PREFIX + 4],
            std::slice::from_ref(&(0..4)),
            false,
        );
        runtime.active_storage.pop();
        runtime
            .active_storage
            .push(
                Value::function(f.clone()),
                Value::undefined(),
                None,
                4,
                0,
                0,
                0,
            )
            .unwrap();
        let context = Context {
            runtime: &mut runtime,
            activation: ActivationBorrow::Frame(0),
            native: None,
        };
        assert!(context.caller().strict);
        assert_eq!(
            context
                .activation
                .this_value(&context.runtime.active_storage),
            Ok(Value::undefined())
        );
        assert_ne!(context.caller().variable_identity(), identity);
        assert_eq!(view.this_value(), Ok(Value::number(1.0)));
    }
    fn poisoned_pool() -> StackPool {
        let mut storage = FrameStorage {
            poison: true,
            ..FrameStorage::default()
        };
        storage
            .push(Value::undefined(), Value::number(1.0), None, 4, 0, 0, 0)
            .unwrap();
        storage.registers[PREFIX] = Value::number(42.0);
        clear_written(
            &mut storage.registers[PREFIX..PREFIX + 4],
            std::slice::from_ref(&(0..4)),
            true,
        );
        storage.pop();
        let mut pool = StackPool::default();
        pool.put(storage);
        pool
    }
    #[test]
    fn poisoned_releases_are_checked_and_cleared_on_rebind() {
        let mut pool = poisoned_pool();
        let storage = pool.take(true);
        assert!(storage.frames.is_empty());
        assert!(
            storage
                .registers
                .iter()
                .all(|v| matches!(v.view(), crate::ValueView::Undefined))
        );
    }
    #[test]
    #[should_panic(expected = "released stack poison changed")]
    fn a_write_to_a_poisoned_release_is_caught_on_rebind() {
        let mut pool = poisoned_pool();
        pool.stacks.last_mut().unwrap().registers[0] = Value::number(2.0);
        pool.take(true);
    }
    #[test]
    fn retained_stack_count_and_bytes_include_header_capacity() {
        let mut pool = StackPool::default();
        for _ in 0..100 {
            let mut storage = FrameStorage::default();
            storage.reserve(512).unwrap();
            storage.frames.reserve(4);
            pool.put(storage);
        }
        assert!(pool.stacks.len() <= 64);
        assert!(pool.general.retained_bytes() <= super::super::frame_pool::MAX_BYTES);
        assert!(pool.stacks.iter().all(|s| s.retained_bytes() <= 16 * 1024));
    }

    #[test]
    fn store_and_clear_slot_drop_heap_values_and_overwrite_primitives() {
        use std::rc::Rc;

        let make_tracked = || {
            let rc = Rc::new(num_bigint::BigInt::from(123456));
            let weak = Rc::downgrade(&rc);
            (Value::bigint_ref(rc), weak)
        };

        // Primitive -> Primitive overwrites
        let mut slot = Value::undefined();
        store_number_slot(&mut slot, 3.5);
        assert_eq!(slot, Value::number(3.5));
        store_bool_slot(&mut slot, true);
        assert_eq!(slot, Value::boolean(true));
        store_slot(&mut slot, Value::null());
        assert_eq!(slot, Value::null());
        clear_slot(&mut slot);
        assert_eq!(slot, Value::undefined());

        // Heap -> Number drops heap immediately
        let (heap, weak) = make_tracked();
        store_slot(&mut slot, heap);
        assert!(weak.upgrade().is_some());
        store_number_slot(&mut slot, -0.0);
        assert!(weak.upgrade().is_none());
        assert!(
            matches!(slot.view(), crate::ValueView::Number(n) if n == 0.0 && n.is_sign_negative())
        );

        // Heap -> Boolean drops heap immediately
        let (heap, weak) = make_tracked();
        store_slot(&mut slot, heap);
        assert!(weak.upgrade().is_some());
        store_bool_slot(&mut slot, false);
        assert!(weak.upgrade().is_none());
        assert_eq!(slot, Value::boolean(false));

        // Heap -> Undefined (clear_slot) drops heap immediately
        let (heap, weak) = make_tracked();
        store_slot(&mut slot, heap);
        assert!(weak.upgrade().is_some());
        clear_slot(&mut slot);
        assert!(weak.upgrade().is_none());
        assert_eq!(slot, Value::undefined());

        // Heap -> Heap drops old heap immediately
        let (heap1, weak1) = make_tracked();
        let (heap2, weak2) = make_tracked();
        store_slot(&mut slot, heap1);
        store_slot(&mut slot, heap2);
        assert!(weak1.upgrade().is_none());
        assert!(weak2.upgrade().is_some());
        crate::value::teardown::clear_value(&mut slot);
        assert!(weak2.upgrade().is_none());
        assert_eq!(slot, Value::undefined());

        // copy_reg_slot_fast across primitive and heap sources
        let (heap, weak) = make_tracked();
        let mut regs = [
            Value::undefined(),
            Value::number(7.0),
            Value::boolean(true),
            heap,
        ];
        copy_reg_slot_fast(&mut regs, 0, 1);
        assert_eq!(regs[0], Value::number(7.0));
        copy_reg_slot_fast(&mut regs, 0, 2);
        assert_eq!(regs[0], Value::boolean(true));
        copy_reg_slot_fast(&mut regs, 0, 3);
        assert_eq!(weak.strong_count(), 2);
        copy_reg_slot_fast(&mut regs, 0, 1);
        assert_eq!(weak.strong_count(), 1);
        clear_slot(&mut regs[3]);
        assert!(weak.upgrade().is_none());

        // copy_value_into_slot with Null drops heap immediately and overwrites primitives
        let (heap, weak) = make_tracked();
        store_slot(&mut slot, heap);
        assert!(weak.upgrade().is_some());
        copy_value_into_slot(&mut slot, &Value::null());
        assert!(weak.upgrade().is_none());
        assert_eq!(slot, Value::null());

        // clone_non_number_value_cold preserves Boolean, Null, Undefined, and heap Rc
        let (heap, weak) = make_tracked();
        assert_eq!(
            clone_non_number_value_cold(&Value::boolean(true)),
            Value::boolean(true)
        );
        assert_eq!(clone_non_number_value_cold(&Value::null()), Value::null());
        assert_eq!(
            clone_non_number_value_cold(&Value::undefined()),
            Value::undefined()
        );
        let cloned = clone_non_number_value_cold(&heap);
        assert_eq!(weak.strong_count(), 2);
        drop(cloned);
        drop(heap);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn bitwise_ops_and_cross_realm_named_reads_stay_exact() {
        let out = crate::eval_test262(
            "function f(a, b) {
                return [
                    a << b, a >> b, a >>> b,
                    a & b, a ^ b, a | b,
                    ~a, ~b,
                    Boolean(0n), Boolean(1n), Boolean(__quickjsRustIsHTMLDDA),
                ].join(',');
            }
            let r1 = f(-1, 1);
            let r2 = f(0x1_0000_0005, 33);
            let r3 = f(NaN, Infinity);
            let realm = __quickjsRustCreateRealm().global;
            let foreign = realm.eval('({ x: 41, s: \"hi\", b: true, n: null, u: undefined })');
            let local = { x: 1, s: 'lo', b: false, n: null, u: undefined };
            function readAll(o) {
                return [o.x, o.s, o.b, o.n, o.u].join(':');
            }
            let acc = '';
            for (let i = 0; i < 6; i++) {
                acc = readAll(i % 2 === 0 ? local : foreign);
            }
            r1 + '|' + r2 + '|' + r3 + '|' + readAll(local) + '|' + acc;",
        )
        .expect("bitwise and cross-realm script evaluates");
        assert_eq!(
            out,
            Value::string_from_utf8(
                "-2,-1,2147483647,1,-2,-1,0,-2,false,true,false|10,2,2,1,36,37,-6,-34,false,true,false|0,0,0,0,0,0,-1,-1,false,true,false|1:lo:false::|41:hi:true::"
            )
        );
    }
}
