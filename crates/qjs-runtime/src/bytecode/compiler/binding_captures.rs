//! Link capture inputs once, while parent and child declaration plans are live.
//!
//! Routes follow the child's received-slot order, including unresolved names;
//! activation setup must never compress away a missing route and shift cells.

use crate::binding::LocalSlot;
use crate::bytecode::ir::{Bytecode, Local, Op};
use crate::value::name_hash::NameMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum CaptureRoute {
    ParentLocal(LocalSlot),
    ParentUpvalue(usize),
    Named,
}

#[inline(never)]
pub(in crate::bytecode) fn link_children(code: &mut [Op], locals: &[Local], global_scope: bool) {
    if !code
        .iter()
        .any(|op| matches!(op, Op::NewFunction(_) | Op::NewClass { .. }))
    {
        return;
    }
    // Match Bytecode::local_slot: lexical captures take precedence below,
    // otherwise the first same-named local supplies the existing fallback.
    let mut slots = NameMap::default();
    for (slot, local) in locals.iter().enumerate() {
        if !(local.compiler_temporary || global_scope && local.hoisted && !local.parameter) {
            slots.entry(local.name.as_str()).or_insert(slot);
        }
    }
    let mut received = vec![u32::MAX; locals.len()];
    let mut received_idx = 0_u32;
    for (slot, local) in locals.iter().enumerate() {
        if local.is_received_upvalue() {
            received[slot] = received_idx;
            received_idx += 1;
        }
    }
    for op in code {
        match op {
            Op::NewFunction(func) => {
                link_child(
                    &mut func.bytecode,
                    &func.lexical_captures,
                    locals,
                    &slots,
                    &received,
                );
            }
            Op::NewClass { definition } => {
                let def = Rc::get_mut(definition)
                    .expect("class definition is uniquely owned during compilation");
                def.visit_child_bytecodes_mut(&mut |bytecode, lexical_captures| {
                    link_child(bytecode, lexical_captures, locals, &slots, &received);
                });
            }
            _ => {}
        }
    }
}

fn link_child(
    child: &mut Rc<Bytecode>,
    captures: &[(String, usize)],
    locals: &[Local],
    slots: &NameMap<&str, usize>,
    received: &[u32],
) {
    let child = Rc::get_mut(child).expect("child bytecode is uniquely owned during compilation");
    child.binding_plan.received = child
        .received_upvalue_slots()
        .iter()
        .map(|&slot| {
            let name = child.locals[slot].name.as_str();
            let parent = captures
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, slot)| *slot)
                .or_else(|| {
                    slots
                        .get(name)
                        .copied()
                        .filter(|&slot| !locals[slot].compiler_temporary)
                });
            match parent {
                Some(slot) => {
                    let index = received.get(slot).copied().unwrap_or(u32::MAX);
                    if index == u32::MAX {
                        CaptureRoute::ParentLocal(LocalSlot(slot))
                    } else {
                        CaptureRoute::ParentUpvalue(index as usize)
                    }
                }
                None => CaptureRoute::Named,
            }
        })
        .collect();
}
