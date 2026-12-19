//! Cold out-of-line captured-local and `LAZY_ARGUMENTS` property-read helpers
//! for `inline_props`.

use super::super::inline_data::{FrameMeta, with_captured_local_ref};
use super::super::*;
use super::realm_array_has_no_index_hazard;
use crate::bytecode::frame_bank::{clear_slot, store_slot};

#[cold]
#[inline(never)]
pub(super) fn try_read_lazy_arguments_index_in_regs(
    regs: &[Value],
    meta: FrameMeta<'_>,
    slot: usize,
    index: usize,
) -> Option<Value> {
    if (meta.header_flags() & crate::bytecode::frame_bank::LAZY_ARGUMENTS) == 0 {
        return None;
    }
    let bc = meta.bytecode();
    if bc.binding_plan.arguments_slot != Some(slot) {
        return None;
    }
    let num_regs = usize::from(bc.reg_code.num_registers);
    let argc = regs.len().saturating_sub(num_regs);
    if index >= argc {
        return None;
    }
    if !bc.is_strict()
        && let Some(pslot) = bc.mapped_argument_slot(index)
    {
        Some(crate::bytecode::vm_bindings::clone_local_value(
            &regs[pslot],
        ))
    } else {
        Some(crate::bytecode::vm_bindings::clone_local_value(
            &regs[num_regs + index],
        ))
    }
}

#[cold]
#[inline(never)]
pub(super) fn try_fast_get_index_captured_local(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: usize,
    slot: usize,
    index: usize,
    assign_dst: bool,
) -> bool {
    let read_from_val = |obj_ref: &Value| {
        if let Some(elements) = obj_ref.as_array() {
            elements
                .direct_dense_index_fast(index)
                .or_else(|| elements.direct_dense_index_value(index))
        } else if let Some(text) = obj_ref.as_js_string() {
            text.unit_at(index)
                .map(|u| Value::string(crate::JsString::from_code_unit(u)))
        } else if let Some(object) = obj_ref.as_object() {
            crate::typed_array::try_read_index_value_fast(object, index)
        } else {
            None
        }
    };
    let value = if (64..128).contains(&slot) && (active.fast_read_locals & (1_u128 << slot)) != 0 {
        read_from_val(&regs[slot])
    } else if let Some(v) = with_captured_local_ref(active, meta, slot, read_from_val) {
        Some(v)
    } else {
        try_read_lazy_arguments_index_in_regs(regs, meta, slot, index)
    };
    let Some(value) = value else {
        return false;
    };
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(&mut regs[dst], value);
    true
}

#[cold]
#[inline(never)]
pub(super) fn read_computed_number_prop_fallback(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    obj_ref: &Value,
    index: usize,
) -> Option<Value> {
    match obj_ref.view() {
        crate::ValueView::Array(elements) => (elements.index_is_absent(index)
            && realm_array_has_no_index_hazard(realm, elements))
        .then_some(Value::undefined()),
        crate::ValueView::Object(object) => {
            if index <= crate::property::atom::SMALL_INT_KEY_MAX as usize
                && let Some(key_js) = domain.small_int_string(index as i32)
            {
                object.read_computed_string_prop_fast(&key_js)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[inline(always)]
fn read_computed_prop_refs(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    obj_ref: &Value,
    key_ref: &Value,
) -> Option<Value> {
    match key_ref.view() {
        crate::ValueView::Number(number) => {
            let index = array_index_from_number(number)?;
            if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                return None;
            }
            match obj_ref.view() {
                crate::ValueView::Array(elements) => elements
                    .direct_dense_index_value(index)
                    .or_else(|| read_computed_number_prop_fallback(realm, domain, obj_ref, index)),
                crate::ValueView::Object(object) => {
                    crate::typed_array::try_read_index_value_fast(object, index).or_else(|| {
                        read_computed_number_prop_fallback(realm, domain, obj_ref, index)
                    })
                }
                crate::ValueView::String(text) => text
                    .unit_at(index)
                    .map(|u| Value::string(crate::JsString::from_code_unit(u))),
                _ => None,
            }
        }
        crate::ValueView::String(name) => match obj_ref.view() {
            crate::ValueView::Object(receiver) => receiver.read_computed_string_prop_fast(name),
            _ => None,
        },
        _ => None,
    }
}

#[cold]
#[inline(never)]
pub(super) fn try_fast_get_prop_captured(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    obj_reg: u16,
    key_reg: u16,
    flags: u8,
) -> bool {
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    let key_captured =
        key_is_local && (key_reg >= 128 || (active.fast_read_locals & (1_u128 << key_reg)) == 0);
    let obj_captured =
        obj_is_local && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0);
    let value = if obj_captured
        && (meta.header_flags() & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0
        && meta.bytecode().binding_plan.arguments_slot == Some(obj_reg as usize)
    {
        let idx = if key_captured {
            with_captured_local_ref(active, meta, key_reg as usize, |key_ref| {
                key_ref.as_number().and_then(array_index_from_number)
            })
        } else {
            regs[key_reg as usize]
                .as_number()
                .and_then(array_index_from_number)
        };
        idx.and_then(|index| {
            try_read_lazy_arguments_index_in_regs(regs, meta, obj_reg as usize, index)
        })
    } else if obj_captured && !key_captured {
        with_captured_local_ref(active, meta, obj_reg as usize, |obj_ref| {
            read_computed_prop_refs(
                meta.realm(),
                meta.domain(),
                obj_ref,
                &regs[key_reg as usize],
            )
        })
    } else if !obj_captured && key_captured {
        with_captured_local_ref(active, meta, key_reg as usize, |key_ref| {
            read_computed_prop_refs(
                meta.realm(),
                meta.domain(),
                &regs[obj_reg as usize],
                key_ref,
            )
        })
    } else {
        None
    };
    if let Some(value) = value {
        if !key_is_local && dst != key_reg {
            clear_slot(&mut regs[key_reg as usize]);
        }
        if !obj_is_local && dst != obj_reg {
            clear_slot(&mut regs[obj_reg as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
    false
}
