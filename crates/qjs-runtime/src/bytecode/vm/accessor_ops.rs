//! Accessors on the frame stack of the running VM.
//!
//! A property read or write that finds an admitted JS accessor hands it back
//! instead of calling it. The opcode then pushes the accessor's clean frame, and
//! its return continues the caller, so no nested `Vm` runs. That is possible
//! only where the frame's return value is the whole remaining effect of the
//! opcode: a getter whose destination is a plain register, and a setter whose
//! result is discarded. A destination that is a captured, constant or
//! uninitialized local is assigned after the getter returns, and an assignment
//! used as a value yields the assigned value; those run the accessor to
//! completion first ([`Vm::run_accessor`]).

use super::super::frame_stack::FrameExit;
use super::super::vm_call_fast::frame_call_plan_if_admitted_for_argc;
use super::super::vm_props::ordinary_chain_accessor;
use super::{NO_REG, Vm};
use crate::{Function, JsString, Property, RuntimeError, Value};

/// An admitted JS accessor, ready to be called.
pub(in crate::bytecode) struct AccessorCall {
    function: Function,
    /// The function's call plan for the argument count of its kind.
    plan: u16,
    receiver: Value,
}

/// What a property read found.
pub(in crate::bytecode) enum PropertyRead {
    Value(Value),
    Getter(AccessorCall),
}

/// What a property write did, or still has to do.
pub(in crate::bytecode) enum PropertyWrite {
    /// The write is over; the value is the result of the assignment.
    Done(Value),
    Setter(AccessorCall, Value),
}

impl Vm<'_, '_> {
    /// The outcome of reading accessor `property` through `receiver`. Getters
    /// that no clean frame can run are called here.
    pub(in crate::bytecode) fn read_accessor(
        &mut self,
        property: Property,
        receiver: Value,
    ) -> Result<PropertyRead, RuntimeError> {
        let Some(getter) = property.getter() else {
            return Ok(PropertyRead::Value(Value::undefined()));
        };
        if let Some(function) = getter.as_function()
            && let Some(plan) = frame_call_plan_if_admitted_for_argc(function, 0)
        {
            return Ok(PropertyRead::Getter(AccessorCall {
                function: function.clone(),
                plan,
                receiver,
            }));
        }
        let getter = getter.clone();
        self.with_context(|env| {
            crate::function::call_function(getter, receiver, Vec::new(), env, false)
        })
        .map(PropertyRead::Value)
    }

    /// `property`'s setter as a call on `receiver`, if a clean frame can run it.
    pub(in crate::bytecode) fn admitted_setter(
        property: &Property,
        receiver: &Value,
    ) -> Option<AccessorCall> {
        let function = property.setter()?.as_function()?;
        let plan = frame_call_plan_if_admitted_for_argc(function, 1)?;
        Some(AccessorCall {
            function: function.clone(),
            plan,
            receiver: receiver.clone(),
        })
    }

    /// The accessor property a read or write of `key` on an ordinary object
    /// finds along its prototype chain.
    pub(in crate::bytecode) fn ordinary_accessor(
        receiver: &Value,
        key: &JsString,
    ) -> Option<Property> {
        let object = receiver.as_ordinary_object()?;
        if crate::typed_array::is_typed_array_object(object) || object.is_module_namespace_exotic()
        {
            return None;
        }
        ordinary_chain_accessor(object, key)
    }

    /// Calls `call` in a nested `Vm` and returns its result.
    fn run_accessor(
        &mut self,
        call: AccessorCall,
        arguments: &[Value],
    ) -> Result<Value, RuntimeError> {
        self.runtime
            .stack_policy
            .check_call_entry_in_realm(self.realm())?;
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        super::eval_shared_stack_direct_leaf(
            Value::function(call.function),
            call.receiver,
            None,
            arguments,
            self.runtime,
            call.plan,
            false,
        )
    }

    /// Finishes an opcode that read a property into `dst`: a register, or a
    /// local to assign when `assign_dst` is set.
    #[inline]
    pub(in crate::bytecode) fn settle_property_read(
        &mut self,
        dst: u16,
        read: PropertyRead,
        assign_dst: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match read {
            PropertyRead::Value(value) => {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                Ok(None)
            }
            PropertyRead::Getter(call) => self.settle_getter(dst, call, assign_dst),
        }
    }

    #[inline(never)]
    fn settle_getter(
        &mut self,
        dst: u16,
        call: AccessorCall,
        assign_dst: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if !assign_dst || self.is_plain_assignable_local(dst) {
            let pushed = self.push_indirect_frame(
                dst,
                call.function,
                call.receiver,
                call.plan,
                0,
                |_, _| {},
            );
            return self.settle_indirect_push(pushed);
        }
        let result = self.run_accessor(call, &[]);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(None)
    }

    /// Finishes an opcode that wrote a property, leaving the assigned value in
    /// `dst` unless it is discarded.
    pub(super) fn settle_property_write(
        &mut self,
        dst: u16,
        write: PropertyWrite,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match write {
            PropertyWrite::Done(value) => {
                if !discard {
                    self.write_reg(dst, value);
                }
                Ok(None)
            }
            PropertyWrite::Setter(call, value) if discard => {
                let pushed = self.push_indirect_frame(
                    NO_REG,
                    call.function,
                    call.receiver,
                    call.plan,
                    1,
                    |_, window| window.put(0, value),
                );
                self.settle_indirect_push(pushed)
            }
            PropertyWrite::Setter(call, value) => {
                let result = self.run_accessor(call, std::slice::from_ref(&value));
                if self.handle_runtime_result(result)?.is_some() {
                    self.write_reg(dst, value);
                }
                Ok(None)
            }
        }
    }

    /// Whether assigning local `slot` is nothing but a store to its register.
    #[inline(always)]
    pub(super) fn is_plain_assignable_local(&self, slot: u16) -> bool {
        slot < 128 && (self.active.fast_assign_locals & (1_u128 << slot)) != 0
    }
}
