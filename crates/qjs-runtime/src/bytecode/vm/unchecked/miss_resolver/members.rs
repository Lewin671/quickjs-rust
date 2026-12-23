//! Members whose access calls a function or needs the running method: accessor
//! properties, `super` lookups and private names.
//!
//! A getter's frame returns straight into the opcode's destination, so that must
//! be a plain register. The value of an assignment does not depend on the
//! setter; it is stored before the setter runs, whose own result is discarded.

use super::Miss;
use crate::bytecode::frame_bank::{DIRECT_EVAL_WITH_STACK, clear_slot, store_slot};
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_SET_DISCARD, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS,
    FLAG_SET_NAMED_VAL_LOCAL, NO_REG, NamedGetSite, RegOp,
};
use crate::bytecode::vm::unchecked::AfterPc;
use crate::bytecode::vm::unchecked::exec_frame::{ExecCtx, ExecFrameRef};
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_private::{PrivateRead, PrivateWrite, read_private, write_private};
use crate::{Function, Value};

/// `object.name` with the object in a temporary or a local.
#[inline(never)]
pub(super) fn get_named<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    if !miss.is_result_register(inst.a) {
        return None;
    }
    let captured;
    let receiver = if inst.b != NO_REG {
        miss.registers().get(usize::from(inst.b))?
    } else if let Some(local) = miss.register_local(inst.c) {
        local
    } else {
        captured = miss.captured_local(usize::from(inst.c))?;
        &captured
    };
    let getter = miss.get_site()?.cache.cached_getter(receiver)?;
    let call = miss.admit(&getter, receiver, 0)?;
    if inst.b != NO_REG {
        clear_slot(&mut miss.registers_mut()[usize::from(inst.b)]);
    }
    Some(miss.open(getter, call).enter(inst.a))
}

/// `this.name`.
#[inline(never)]
pub(super) fn get_this_named<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let miss = Miss::new(ctx, frame, after);
    let dst = miss.inst.a;
    if !miss.is_result_register(dst) {
        return None;
    }
    let receiver = miss.this_value()?;
    let getter = miss.get_site()?.cache.cached_getter(receiver)?;
    let call = miss.admit(&getter, receiver, 0)?;
    Some(miss.open(getter, call).enter(dst))
}

/// The method of `object.name(...)`. An object from a local is copied in front
/// of it; one in a temporary is there already.
#[inline(never)]
pub(super) fn get_method_named<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    let from_local = inst.c != NO_REG;
    let receiver = if from_local {
        miss.local(inst.c)?
    } else {
        clone_local_value(miss.registers().get(usize::from(inst.b))?)
    };
    let getter = miss.get_site()?.cache.cached_getter(&receiver)?;
    let call = miss.admit(&getter, &receiver, 0)?;
    let dst = inst.a + u16::from(from_local);
    if from_local {
        store_slot(&mut miss.registers_mut()[usize::from(inst.a)], receiver);
    }
    Some(miss.open(getter, call).enter(dst))
}

/// The method of `this.name(...)`, with `this` in front of it.
#[inline(never)]
pub(super) fn get_this_method_named<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let dst = miss.inst.a;
    let receiver = clone_local_value(miss.this_value()?);
    let getter = miss.get_site()?.cache.cached_getter(&receiver)?;
    let call = miss.admit(&getter, &receiver, 0)?;
    store_slot(&mut miss.registers_mut()[usize::from(dst)], receiver);
    Some(miss.open(getter, call).enter(dst + 1))
}

/// `object.name = value`.
#[inline(never)]
pub(super) fn set_named<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    let site = miss.code().named_set_sites.get(inst.imm as usize)?;
    let cache = site.cache.as_ref()?;
    let from_this = (inst.flags & FLAG_SET_NAMED_OBJ_THIS) != 0;
    let from_local = (inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
    let receiver = if from_this {
        clone_local_value(miss.this_value()?)
    } else if from_local {
        miss.local(inst.b)?
    } else {
        clone_local_value(miss.registers().get(usize::from(inst.b))?)
    };
    if receiver.as_ordinary_object()?.blocks_inline_object_write() {
        return None;
    }
    let setter = cache.cached_setter(&receiver)?;
    let value_is_temporary = (inst.flags & FLAG_SET_NAMED_VAL_LOCAL) == 0;
    let value = if value_is_temporary {
        clone_local_value(miss.registers().get(usize::from(inst.c))?)
    } else {
        miss.local(inst.c)?
    };
    let call = miss.admit(&setter, &receiver, 1)?;
    let registers = miss.registers_mut();
    if !from_this && !from_local {
        clear_slot(&mut registers[usize::from(inst.b)]);
    }
    if value_is_temporary {
        clear_slot(&mut registers[usize::from(inst.c)]);
    }
    if (inst.flags & FLAG_SET_DISCARD) == 0 {
        store_slot(
            &mut registers[usize::from(inst.a)],
            clone_local_value(&value),
        );
    }
    let mut entering = miss.open(setter, call);
    entering.parts().1.put(0, value);
    Some(entering.enter(NO_REG))
}

/// `super.name` and the method of `super.name(...)`: a lookup on the
/// [[Prototype]] of the home object, through the site's cache.
#[inline(never)]
pub(super) fn super_get<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let inst = miss.inst;
    let site = miss.get_site()?;
    if site.is_length {
        return None;
    }
    let receiver = clone_local_value(miss.meta().initialized_receiver()?);
    let base = miss.running_method()?.plain_super_lookup_base()?;
    let is_method = inst.op == RegOp::SuperMethod;
    let dst = inst.a + u16::from(is_method);
    let domain = miss.realm().atoms();
    let bytecode = miss.frame.bytecode();
    let registers = miss.registers_mut();
    let found = &mut registers[usize::from(dst)];
    let hit = match base.as_ordinary_object() {
        Some(object) if !object.blocks_inline_object_read() => {
            site.cache
                .get_slow_into(domain, Some(bytecode), Some(site.name), object, found)
        }
        Some(_) => return None,
        None => site.cache.get_value_into(&base, found),
    };
    if hit {
        if is_method {
            store_slot(&mut registers[usize::from(inst.a)], receiver);
        }
        return Some(miss.finish());
    }
    let getter = site.cache.cached_getter(&base)?;
    let call = miss.admit(&getter, &receiver, 0)?;
    if is_method {
        store_slot(&mut miss.registers_mut()[usize::from(inst.a)], receiver);
    }
    Some(miss.open(getter, call).enter(dst))
}

/// `object.#name`.
#[inline(never)]
pub(super) fn get_private<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let (dst, object) = (miss.inst.a, usize::from(miss.inst.b));
    let name = miss.private_name()?;
    let receiver = miss.registers().get(object)?;
    match read_private(miss.running_method()?, receiver, name)? {
        PrivateRead::Value(value) => {
            let registers = miss.registers_mut();
            clear_slot(&mut registers[object]);
            store_slot(&mut registers[usize::from(dst)], value);
            Some(miss.finish())
        }
        PrivateRead::Getter(getter) => {
            let call = miss.admit(&getter, receiver, 0)?;
            clear_slot(&mut miss.registers_mut()[object]);
            Some(miss.open(getter, call).enter(dst))
        }
    }
}

/// `object.#name = value`.
#[inline(never)]
pub(super) fn set_private<'s, 'c>(
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
) -> Option<ExecFrameRef<'s, 'c>> {
    let mut miss = Miss::new(ctx, frame, after);
    let (dst, object, source) = (
        usize::from(miss.inst.a),
        usize::from(miss.inst.b),
        usize::from(miss.inst.c),
    );
    let name = miss.private_name()?;
    let receiver = miss.registers().get(object)?;
    let value = miss.registers().get(source)?;
    match write_private(miss.running_method()?, receiver, name, value)? {
        PrivateWrite::Done => {
            let registers = miss.registers_mut();
            let value = std::mem::replace(&mut registers[source], Value::undefined());
            clear_slot(&mut registers[object]);
            store_slot(&mut registers[dst], value);
            Some(miss.finish())
        }
        PrivateWrite::Setter(setter) => {
            let call = miss.admit(&setter, receiver, 1)?;
            let registers = miss.registers_mut();
            let value = std::mem::replace(&mut registers[source], Value::undefined());
            clear_slot(&mut registers[object]);
            store_slot(&mut registers[dst], clone_local_value(&value));
            let mut entering = miss.open(setter, call);
            entering.parts().1.put(0, value);
            Some(entering.enter(NO_REG))
        }
    }
}

impl<'c> Miss<'_, '_, 'c> {
    #[inline(always)]
    fn get_site(&self) -> Option<&'c NamedGetSite> {
        self.code().named_get_sites.get(self.inst.imm as usize)
    }

    /// Whether writing the opcode's result to `dst` is only a register store.
    #[inline(always)]
    fn is_result_register(&self, dst: u16) -> bool {
        (self.inst.flags & FLAG_DST_ASSIGN_LOCAL) == 0
            || (dst < 128 && (self.active().fast_assign_locals & (1_u128 << dst)) != 0)
    }

    /// The frame's receiver, unless a `with` or an eval scope could be in between.
    #[inline(always)]
    fn this_value(&self) -> Option<&'c Value> {
        if (self.header().flags & DIRECT_EVAL_WITH_STACK) != 0 {
            return None;
        }
        self.meta().initialized_receiver()
    }

    /// The function that the frame runs, if it is its own home for `super` and
    /// private names.
    #[inline(always)]
    fn running_method(&self) -> Option<&'c Function> {
        if !self.has_plain_activation() {
            return None;
        }
        self.meta().callee_fn()
    }

    #[inline(always)]
    fn private_name(&self) -> Option<&'c str> {
        let strings = &self.frame.bytecode().reg_code.strings;
        strings.get(self.inst.imm as usize).map(AsRef::as_ref)
    }
}
