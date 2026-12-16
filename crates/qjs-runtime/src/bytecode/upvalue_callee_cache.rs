//! Per-received-upvalue inline callee cache for immutable captured bindings.
//!
//! Stores precomputed scalar `ExecFrame` push metadata for static-active
//! `PLAN_PLAIN_NO_RECV_FAST` callees held in provably immutable received
//! upvalues (`stable_readonly_upvalue_slots` or initialized lexical `const`
//! `BindingCell`s). Every scalar field lives in its own `Cell<T>` so hot
//! `CallLocal` hits load fields directly into registers without `RefCell`
//! borrows or stack-copying a large descriptor struct, while `pinned` roots the
//! active `(BindingCell, Function)` pair to guarantee zero-ABA cell-address
//! identity and full cycle-GC/domain-teardown visibility.

use std::cell::{Cell, RefCell};
use std::fmt;

use crate::Function;
use crate::binding::BindingCell;
use crate::context::Realm;

use super::frame_bank::EXEC_STATIC_ACTIVE;
use super::global_binding_cache::borrowed_static_callee_of;
use super::ir::Bytecode;
use super::reg_code::RegInst;
use super::vm::ActiveFrameCache;
use super::vm_call_fast::PLAN_PLAIN_NO_RECV_FAST;

pub(in crate::bytecode) const UPVALUE_CALLEE_EMPTY: u8 = 0;
pub(in crate::bytecode) const UPVALUE_CALLEE_BORROWED_STATIC: u8 = 1;
pub(in crate::bytecode) const UPVALUE_CALLEE_OWNED_STATIC: u8 = 2;

pub(in crate::bytecode) struct UpvalueCalleeCache {
    cell_addr: Cell<usize>,
    kind: Cell<u8>,
    plan: Cell<u16>,
    callee_width: Cell<u16>,
    param_count: Cell<u16>,
    param_base: Cell<u16>,
    callee_flags: Cell<u32>,
    active_ptr: Cell<*mut ActiveFrameCache>,
    resume_pc: Cell<*const RegInst>,
    bytecode: Cell<*const Bytecode>,
    realm: Cell<*const Realm>,
    written_ranges_hi: Cell<u64>,
    pinned: RefCell<Option<(BindingCell, Function)>>,
}

impl Default for UpvalueCalleeCache {
    fn default() -> Self {
        Self {
            cell_addr: Cell::new(0),
            kind: Cell::new(UPVALUE_CALLEE_EMPTY),
            plan: Cell::new(0),
            callee_width: Cell::new(0),
            param_count: Cell::new(0),
            param_base: Cell::new(0),
            callee_flags: Cell::new(0),
            active_ptr: Cell::new(std::ptr::null_mut()),
            resume_pc: Cell::new(std::ptr::null()),
            bytecode: Cell::new(std::ptr::null()),
            realm: Cell::new(std::ptr::null()),
            written_ranges_hi: Cell::new(0),
            pinned: RefCell::new(None),
        }
    }
}

impl Clone for UpvalueCalleeCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for UpvalueCalleeCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UpvalueCalleeCache")
            .field("populated", &(self.cell_addr.get() != 0))
            .field("kind", &self.kind.get())
            .finish()
    }
}

impl UpvalueCalleeCache {
    #[inline(always)]
    pub(in crate::bytecode) fn cell_addr(&self) -> usize {
        self.cell_addr.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn kind(&self) -> u8 {
        self.kind.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn plan(&self) -> u16 {
        self.plan.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn callee_width(&self) -> u16 {
        self.callee_width.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn param_count(&self) -> u16 {
        self.param_count.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn param_base(&self) -> u16 {
        self.param_base.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn callee_flags(&self) -> u32 {
        self.callee_flags.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn active_ptr(&self) -> *mut ActiveFrameCache {
        self.active_ptr.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn resume_pc(&self) -> *const RegInst {
        self.resume_pc.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn bytecode(&self) -> *const Bytecode {
        self.bytecode.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn realm(&self) -> *const Realm {
        self.realm.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn written_ranges_hi(&self) -> u64 {
        self.written_ranges_hi.get()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn clone_pinned_callee(&self) -> Option<Function> {
        self.pinned.borrow().as_ref().map(|(_, f)| f.clone())
    }

    pub(in crate::bytecode) fn clear(&self) {
        self.cell_addr.set(0);
        self.kind.set(UPVALUE_CALLEE_EMPTY);
        *self.pinned.borrow_mut() = None;
    }

    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(pinned) = self.pinned.try_borrow()
            && let Some((cell, func)) = pinned.as_ref()
        {
            visitor.visit_binding_cell(cell);
            visitor.visit_function(func);
        }
    }

    /// Populates this cache entry for an immutable received upvalue `cell`
    /// holding `func` (whose `frame_call_plan` has already been resolved).
    ///
    /// Skips self-recursive callees (`func.bytecode == caller_bc`) so recursive
    /// closures keep using the zero-`Rc::clone` `BORROWED_ANCESTOR_FLAG` path.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn populate_cold(
        &self,
        cell: &BindingCell,
        func: &Function,
        caller_bc: *const Bytecode,
    ) {
        let Some(bc) = func.bytecode.as_deref() else {
            return;
        };
        let bc_ptr = std::ptr::from_ref(bc);
        if std::ptr::eq(bc_ptr, caller_bc) {
            return;
        }
        let Some(tpl) = bc.frame_template() else {
            return;
        };
        let plan = func.frame_call_plan.get();
        if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 {
            return;
        }
        let (
            kind,
            callee_width,
            param_count,
            param_base,
            callee_flags,
            active_ptr,
            resume_pc,
            realm_ptr,
            written_ranges_hi,
        ) = if let Some(desc) = borrowed_static_callee_of(func) {
            (
                UPVALUE_CALLEE_BORROWED_STATIC,
                desc.callee_width,
                desc.param_count,
                desc.param_base,
                desc.callee_flags,
                desc.active_ptr,
                desc.resume_pc,
                desc.realm,
                desc.written_ranges_hi,
            )
        } else {
            let active_ptr = func.fast_active_ptr.get();
            let callee_flags = func.fast_exec_flags.get();
            if active_ptr.is_null() || (callee_flags & EXEC_STATIC_ACTIVE) == 0 {
                return;
            }
            (
                UPVALUE_CALLEE_OWNED_STATIC,
                tpl.num_registers,
                tpl.param_count,
                tpl.contiguous_param_base,
                callee_flags,
                active_ptr,
                bc.reg_code.insts.as_ptr(),
                std::ptr::from_ref(func.creation_realm()),
                tpl.written_ranges_hi,
            )
        };
        // ABA-proof publication order: root `(cell, func)` before publishing `cell_addr`.
        self.cell_addr.set(0);
        *self.pinned.borrow_mut() = Some((cell.clone(), func.clone()));
        self.plan.set(plan);
        self.callee_width.set(callee_width);
        self.param_count.set(param_count);
        self.param_base.set(param_base);
        self.callee_flags.set(callee_flags);
        self.active_ptr.set(active_ptr);
        self.resume_pc.set(resume_pc);
        self.bytecode.set(bc_ptr);
        self.realm.set(realm_ptr);
        self.written_ranges_hi.set(written_ranges_hi);
        self.kind.set(kind);
        self.cell_addr.set(cell.address());
    }
}
