//! Cold out-of-line captured-local and `LAZY_ARGUMENTS` property-read helpers
//! for `inline_props`.

use super::super::inline_data::{
    FrameMeta, can_infallible_assign_dst, with_captured_local_ref, write_infallible_assign_dst,
};
use super::super::*;
use super::{fast_get_named_hot_into, realm_array_has_no_index_hazard};
use crate::bytecode::frame_bank::{clear_slot, store_slot};
use crate::bytecode::reg_code::{FLAG_DST_ASSIGN_LOCAL, NO_REG, NamedGetSite};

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

#[inline]
fn read_index_from_val(obj_ref: &Value, index: usize) -> Option<Value> {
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
}

#[inline]
fn read_named_from_val(meta: FrameMeta<'_>, obj_ref: &Value, site: &NamedGetSite) -> Option<Value> {
    if site.is_length {
        if let Some(array) = obj_ref.as_array() {
            return Some(Value::number(array.len() as f64));
        }
        if let Some(text) = obj_ref.as_js_string() {
            return Some(Value::number(text.len_units() as f64));
        }
    }
    let mut out = Value::undefined();
    fast_get_named_hot_into(
        meta.realm(),
        meta.domain(),
        meta.bytecode(),
        obj_ref,
        site,
        &mut out,
    )
    .then_some(out)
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
    } else if obj_captured && key_captured {
        with_captured_local_ref(active, meta, obj_reg as usize, |obj_ref| {
            with_captured_local_ref(active, meta, key_reg as usize, |key_ref| {
                read_computed_prop_refs(meta.realm(), meta.domain(), obj_ref, key_ref)
            })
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

/// Out-of-loop Phase-1 cold miss handler invoked from `DispatchSegment::run`
/// (strictly outside `run_frame_dispatch_{fast,slow}` so hot-loop register
/// allocation is untouched). Serves:
/// - `GetPropIndex` for captured locals, `LAZY_ARGUMENTS`, and captured `assign_dst`
/// - `GetPropNamed` / `GetThisPropNamed` / `GetProp` when `assign_dst` targets a
///   captured inline/upvalue cell (`!active.fast_assign_slot_hot(dst)`).
#[cold]
#[inline(never)]
pub(in crate::bytecode::vm) fn try_fast_get_cold_miss<'s, 'c>(
    mut regs: super::super::unchecked::RegWindow<'s, '_>,
    frame: super::super::unchecked::FrameRef<'s, 'c>,
    raw: &crate::bytecode::reg_code::RegInst,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let dst = raw.a as usize;
    match raw.op {
        RegOp::GetPropIndex => {
            let index = raw.imm as usize;
            if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                return false;
            }
            let assign_dst = (raw.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
            if assign_dst && !can_infallible_assign_dst(active, meta, dst) {
                return false;
            }
            let (value, clear_reg) = if raw.c != NO_REG {
                let slot = raw.c as usize;
                let v = if slot < 128 && (active.fast_read_locals & (1_u128 << slot)) != 0 {
                    read_index_from_val(&regs[slot], index)
                } else if let Some(v) =
                    with_captured_local_ref(active, meta, slot, |o| read_index_from_val(o, index))
                {
                    Some(v)
                } else {
                    try_read_lazy_arguments_index_in_regs(regs, meta, slot, index)
                };
                (v, None)
            } else {
                let obj_reg = raw.b as usize;
                let v = read_index_from_val(&regs[obj_reg], index);
                (v, (obj_reg != dst).then_some(obj_reg))
            };
            let Some(value) = value else {
                return false;
            };
            if let Some(clear_reg) = clear_reg {
                clear_slot(&mut regs[clear_reg]);
            }
            if assign_dst {
                write_infallible_assign_dst(regs, active, meta, dst, value);
            } else {
                store_slot(&mut regs[dst], value);
            }
            true
        }
        RegOp::GetPropNamed => {
            let assign_dst = (raw.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
            if !assign_dst
                || active.fast_assign_slot_hot(dst)
                || !can_infallible_assign_dst(active, meta, dst)
            {
                return false;
            }
            let site = &meta.bytecode().reg_code.named_get_sites()[raw.imm as usize];
            let (value, clear_reg) = if raw.c != NO_REG {
                let slot = raw.c as usize;
                let v = if slot < 128 && (active.fast_read_locals & (1_u128 << slot)) != 0 {
                    read_named_from_val(meta, &regs[slot], site)
                } else if let Some(v) = with_captured_local_ref(active, meta, slot, |o| {
                    read_named_from_val(meta, o, site)
                }) {
                    Some(v)
                } else if site.is_length
                    && (meta.header_flags() & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0
                    && meta.bytecode().binding_plan.arguments_slot == Some(slot)
                {
                    let num_regs = usize::from(meta.bytecode().reg_code.num_registers);
                    let argc = regs.len().saturating_sub(num_regs);
                    Some(Value::number(argc as f64))
                } else {
                    None
                };
                (v, None)
            } else {
                let obj_reg = raw.b as usize;
                let v = read_named_from_val(meta, &regs[obj_reg], site);
                (v, (obj_reg != dst).then_some(obj_reg))
            };
            let Some(value) = value else {
                return false;
            };
            if let Some(clear_reg) = clear_reg {
                clear_slot(&mut regs[clear_reg]);
            }
            write_infallible_assign_dst(regs, active, meta, dst, value);
            true
        }
        RegOp::GetThisPropNamed => {
            let assign_dst = (raw.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
            if !assign_dst
                || active.fast_assign_slot_hot(dst)
                || !can_infallible_assign_dst(active, meta, dst)
                || meta.direct_eval_with_stack()
            {
                return false;
            }
            let Some(receiver) = meta.initialized_receiver() else {
                return false;
            };
            let site = &meta.bytecode().reg_code.named_get_sites()[raw.imm as usize];
            let Some(value) = read_named_from_val(meta, receiver, site) else {
                return false;
            };
            write_infallible_assign_dst(regs, active, meta, dst, value);
            true
        }
        RegOp::GetProp => {
            let flags = raw.flags;
            let assign_dst = (flags & 0x80) != 0;
            if !assign_dst
                || active.fast_assign_slot_hot(dst)
                || !can_infallible_assign_dst(active, meta, dst)
            {
                return false;
            }
            let obj_reg = raw.b as usize;
            let key_reg = raw.c as usize;
            let obj_is_local = (flags & 0x01) != 0;
            let key_is_local = (flags & 0x02) != 0;
            let obj_captured = obj_is_local
                && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0);
            let key_captured = key_is_local
                && (key_reg >= 128 || (active.fast_read_locals & (1_u128 << key_reg)) == 0);
            let value = if obj_captured
                && (meta.header_flags() & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0
                && meta.bytecode().binding_plan.arguments_slot == Some(obj_reg)
            {
                let idx = if key_captured {
                    with_captured_local_ref(active, meta, key_reg, |k| {
                        k.as_number().and_then(array_index_from_number)
                    })
                } else {
                    regs[key_reg].as_number().and_then(array_index_from_number)
                };
                idx.and_then(|index| {
                    try_read_lazy_arguments_index_in_regs(regs, meta, obj_reg, index)
                })
            } else if obj_captured && key_captured {
                with_captured_local_ref(active, meta, obj_reg, |o| {
                    with_captured_local_ref(active, meta, key_reg, |k| {
                        read_computed_prop_refs(meta.realm(), meta.domain(), o, k)
                    })
                })
            } else if obj_captured {
                with_captured_local_ref(active, meta, obj_reg, |o| {
                    read_computed_prop_refs(meta.realm(), meta.domain(), o, &regs[key_reg])
                })
            } else if key_captured {
                with_captured_local_ref(active, meta, key_reg, |k| {
                    read_computed_prop_refs(meta.realm(), meta.domain(), &regs[obj_reg], k)
                })
            } else {
                read_computed_prop_refs(meta.realm(), meta.domain(), &regs[obj_reg], &regs[key_reg])
            };
            let Some(value) = value else {
                return false;
            };
            if !key_is_local && dst != key_reg {
                clear_slot(&mut regs[key_reg]);
            }
            if !obj_is_local && dst != obj_reg {
                clear_slot(&mut regs[obj_reg]);
            }
            write_infallible_assign_dst(regs, active, meta, dst, value);
            true
        }
        _ => false,
    }
}
