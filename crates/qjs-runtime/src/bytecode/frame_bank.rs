//! Contiguous register/frame storage and shared frame-pool owner.
//! Drivers take ownership across re-entry; no slice survives stack growth.
//! Prefix and compiler-declared writes are the only owning slots cleared.
use crate::context::{
    ActivationBorrow, ActivationContext, Context, ExecutionMode, RuntimeServices,
};
use crate::function::Realm;
use crate::{Bytecode, Function, RuntimeError, Value};
use std::cell::{Cell, OnceCell};
use std::rc::Rc;

pub(crate) const PREFIX: usize = 4;
pub(in crate::bytecode) const NO_AUX: u32 = u32::MAX;
/// High-bit tags in `ExecFrame::tail`'s low 32 bits (`!= NO_AUX`) for
/// `EXEC_STATIC_ACTIVE` (`!HAS_INLINE_CELLS`) frames borrowing their callee
/// `Function` without `Rc::clone` on push or `Rc::drop` on return:
/// - `0x0000_0000..BORROWED_GLOBAL_CACHE_FLAG`: caller register `callee_slot`.
/// - `BORROWED_GLOBAL_CACHE_FLAG | str_idx`: caller's `GlobalBindingCache[str_idx].pinned_callee`.
/// - `BORROWED_CALLER_UPVALUE_FLAG | upv_idx`: caller's `Function.upvalues[upv_idx]`.
/// - `BORROWED_ANCESTOR_FLAG | delta`: ancestor `frame.sub(delta)` `prefix[0]`.
///
/// Materialized into `prefix[0]` in forward order by `commit_switched_frames_cold`.
pub(in crate::bytecode) const BORROWED_GLOBAL_CACHE_FLAG: u32 = 1_u32 << 29;
pub(in crate::bytecode) const BORROWED_CALLER_UPVALUE_FLAG: u32 = 1_u32 << 30;
pub(in crate::bytecode) const BORROWED_ANCESTOR_FLAG: u32 = 1_u32 << 31;
pub(in crate::bytecode) const BORROWED_PAYLOAD_MASK: u32 = 0x1FFF_FFFF;
pub(in crate::bytecode) const BORROWED_ANCESTOR_DELTA_MASK: u32 = BORROWED_PAYLOAD_MASK;
/// Bitmask for the 20-bit `cell_base` packed in `prefix[3]` alongside the
/// 32-bit dynamic `local_init_mask` (`20 + 32 = 52 <= 53` exact `f64` bits).
pub(in crate::bytecode) const INLINE_CELL_BASE_MASK: u64 = (1_u64 << 20) - 1;

#[inline(always)]
pub(in crate::bytecode) fn pack_inline_cell_prefix3(cell_base: usize, init_mask_lo: u32) -> Value {
    debug_assert!((cell_base as u64) <= INLINE_CELL_BASE_MASK);
    Value::number(((u64::from(init_mask_lo) << 20) | (cell_base as u64)) as f64)
}

#[inline(always)]
pub(in crate::bytecode) fn unpack_inline_cell_base(prefix3: &Value) -> usize {
    let packed = prefix3
        .as_number()
        .expect("HAS_INLINE_CELLS frame carries packed cell_base in prefix[3]")
        as u64;
    (packed & INLINE_CELL_BASE_MASK) as usize
}

#[inline(always)]
pub(in crate::bytecode) fn unpack_inline_cell_init_mask(prefix3: &Value) -> u32 {
    let packed = prefix3
        .as_number()
        .expect("HAS_INLINE_CELLS frame carries packed init_mask in prefix[3]")
        as u64;
    (packed >> 20) as u32
}
pub(in crate::bytecode) const CONSTRUCT: u32 = 1;
/// Frame carries unmaterialized raw call arguments in
/// `registers[base + bc.reg_code.num_registers .. base + frame.width]`.
/// Invariant: always `CLEAN_SIMPLE` (`HAS_AUX == 0`); demoting to `ColdFrame`
/// or reading `arguments` as a value materializes into `cold.local_upvalues`.
pub(in crate::bytecode) const LAZY_ARGUMENTS: u32 = 1 << 1;
/// Frame owns inline Scope-0 captured `BindingCell`s in `FrameStorage::cells`
/// starting at `cell_base` (encoded in `prefix[3]` alongside `local_init_mask`).
/// During Phase 1 (when `EXEC_HAS_COLD_ENV == 0`), `ExecFrame::tail` caches
/// `*const Option<BindingCell>` pointing directly to `storage.cells[cell_base]`.
///
/// Placed contiguously with `CONSTRUCT` (`1 << 0`) and `LAZY_ARGUMENTS` (`1 << 1`)
/// so `try_fast_return` rejects all three in a single `tst flags, #0x7` instruction.
pub(in crate::bytecode) const HAS_INLINE_CELLS: u32 = 1 << 2;
/// `active_ptr` points to an immutable `&FrameTemplate::clean_active*`.
/// Placed contiguously with `CONSTRUCT`, `LAZY_ARGUMENTS`, and `HAS_INLINE_CELLS`
/// (`0xf`) so `try_fast_return` validates all four bits in a single `and #0xf; cmp #0x8`.
pub(in crate::bytecode) const EXEC_STATIC_ACTIVE: u32 = 1 << 3;
/// Set exclusively on the segment's entry frame for the duration of one
/// `enter_fast_segment` / `resume_fast_generator_segment` call; cleared on exit.
/// Placed adjacent to `EXEC_STATIC_ACTIVE` (`0x18`) for single-byte caller checks.
pub(in crate::bytecode) const EXEC_ENTRY_FRAME: u32 = 1 << 4;
pub(in crate::bytecode) const READONLY_UPVALUES: u32 = 1 << 5;
pub(in crate::bytecode) const DIRECT_MUTABLE_UPVALUES: u32 = 1 << 6;
pub(in crate::bytecode) const REFERENCE_HOOKS: u32 = 1 << 7;
pub(in crate::bytecode) const RECEIVER: u32 = 1 << 8;
/// Structural capability for clean top-level global-root script frames:
/// guarantees `HAS_GLOBAL_ROOT`, `!DIRECT_EVAL_WITH_STACK`,
/// `!HAS_MODULE_IMPORTS`, `!bytecode.contains_direct_eval()`,
/// `!bytecode.has_dynamic_scope_tree()`, and `scope_cursor().is_none()`.
/// Cleared if `set_direct_eval_with_stack(true)` ever runs.
pub(in crate::bytecode) const CLEAN_GLOBAL_SCRIPT: u32 = 1 << 9;
pub(in crate::bytecode) const ROOT_FULL_ENV: u32 = 1 << 10;
pub(in crate::bytecode) const HAS_GLOBAL_ROOT: u32 = 1 << 11;
pub(in crate::bytecode) const HAS_MODULE_IMPORTS: u32 = 1 << 12;
pub(in crate::bytecode) const STRICT: u32 = 1 << 13;
/// Structural capability encoding the `try_captured_cell_load` fast-path
/// invariant in release builds: set only on frames with
/// `(READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)` and guaranteed to have no
/// `binding_scope`, no `scope_cursor`, no `HAS_GLOBAL_ROOT`, no
/// `DIRECT_EVAL_WITH_STACK`, and no `contains_direct_eval`. Cleared atomically
/// on `demote_clean_simple_to_cold()` and on activating a binding scope or
/// direct-eval `with` stack.
pub(in crate::bytecode) const FAST_CAPTURED_CELLS: u32 = 1 << 14;
pub(crate) const LEXICAL_THIS: u32 = 1 << 15;
pub(in crate::bytecode) const HAS_REALM_LEXICALS: u32 = 1 << 16;
/// Placed adjacent to `PROMOTED_GLOBALS` (`1 << 18`) so both
/// `DIRECT_EVAL_WITH_STACK | PROMOTED_GLOBALS` and
/// `PROMOTED_GLOBALS | PROMOTED_RO_UPVALUES` form contiguous 2-bit masks.
pub(in crate::bytecode) const DIRECT_EVAL_WITH_STACK: u32 = 1 << 17;
/// Active only for the duration of a single `enter_fast_segment` call on a
/// `CLEAN_GLOBAL_SCRIPT` frame whose hoisted writable `globalThis` `var`/fn
/// slots `< 64` have been temporarily promoted into `regs[slot]`. Unconditionally
/// cleared and flushed back to `globalThis` + `cold.local_upvalues` immediately
/// after `enter_fast_segment` returns.
pub(in crate::bytecode) const PROMOTED_GLOBALS: u32 = 1 << 18;
/// Active only for the duration of a single `enter_fast_segment` call on a
/// `CLEAN_SIMPLE | READONLY_UPVALUES` frame whose received upvalues `< 64`
/// are temporarily cached in `regs[slot]` (and added to `fast_read_locals`).
/// Unconditionally cleared on return or segment exit before any aliasing op.
pub(in crate::bytecode) const PROMOTED_RO_UPVALUES: u32 = 1 << 19;
/// Eligible `CLEAN_SIMPLE | READONLY_UPVALUES` loop frame whose received
/// upvalues `< 64` may be promoted into `regs[slot]` on depth-0 segment entry.
/// Cleared on a `SegmentTag::Miss` so depth-0 never re-promotes after a miss.
pub(in crate::bytecode) const PROMOTE_RO_UPVALUES: u32 = 1 << 20;
/// Eligible clean `FAST_CALL_NO_UPVALUES` loop frame that mutates undeclared
/// globals and may promote those writable numeric `globalThis` properties into
/// `extra_slots` for one `enter_fast_segment` call.
pub(in crate::bytecode) const PROMOTE_EXTRA_GLOBALS: u32 = 1 << 21;
/// Dynamic promotion-eligibility gate for `CLEAN_GLOBAL_SCRIPT` frames.
/// Kept separate from `CLEAN_GLOBAL_SCRIPT` so unbenefited or saturated scripts
/// can clear this bit and pay zero segment-promotion calls while keeping
/// `CLEAN_GLOBAL_SCRIPT` active for binding/reference fast paths.
pub(in crate::bytecode) const PROMOTE_GLOBAL_SLOTS: u32 = 1 << 22;
/// 2-bit inline written-range count (`0`, `1`, `2`, or `3` = many/cold fallback).
pub(in crate::bytecode) const WRITTEN_RANGE_COUNT_SHIFT: u32 = 23;
pub(in crate::bytecode) const WRITTEN_RANGE_COUNT_MANY: u32 = 0x3;
pub(in crate::bytecode) const CLEAN_SIMPLE: u32 = 1 << 25;
pub(in crate::bytecode) const TARGET: u32 = 1 << 26;
/// Set on the `boundary_depth` root frame during Phase 1.
pub(in crate::bytecode) const EXEC_IS_ROOT: u32 = 1 << 27;
/// Set on `entry_frame` on segment entry, baked into `tpl.base_exec_flags` for
/// every frame pushed in Phase 1, and set on cross-segment callers upon R0 return.
/// Guarantees `regs_ptr` and `resume_pc` were minted in the current segment and
/// bounds `commit_switched_frames_cold` to an `O(1)` backwards suffix walk.
pub(in crate::bytecode) const EXEC_IN_SEGMENT: u32 = 1 << 28;
/// Set ONLY during Phase 1 on `entry_frame` when `tail` points to a
/// stack-scoped [`EntryColdEnv`]. Cleared unconditionally on Phase-1 exit.
pub(in crate::bytecode) const EXEC_HAS_COLD_ENV: u32 = 1 << 29;
/// Frame has a materialized `ActivationContext` in `FrameStorage::owners`.
pub(in crate::bytecode) const HAS_OWNER: u32 = 1 << 30;
/// Frame has a side-table [`FrameAux`] entry (`aux_idx != NO_AUX`).
pub(in crate::bytecode) const HAS_AUX: u32 = 1 << 31;
/// Phase-1 transient flag bits that must never persist past segment exit.
pub(in crate::bytecode) const EXEC_TRANSIENT_FLAGS: u32 =
    EXEC_ENTRY_FRAME | EXEC_IS_ROOT | EXEC_IN_SEGMENT | EXEC_HAS_COLD_ENV;
/// Bitmask of frames eligible for depth-0 global-slot / extra-global promotion.
pub(in crate::bytecode) const SEGMENT_GLOBAL_PROMOTABLE: u32 =
    PROMOTE_GLOBAL_SLOTS | PROMOTE_EXTRA_GLOBALS;
/// Single-bitmask gate in `Vm::dispatch` for all depth-0 segment promotions.
pub(in crate::bytecode) const SEGMENT_PROMOTABLE: u32 =
    PROMOTE_GLOBAL_SLOTS | PROMOTE_RO_UPVALUES | PROMOTE_EXTRA_GLOBALS;
/// Bit-width of [`ExecFrame::written`], which carries the low bits of a
/// `CLEAN_SIMPLE` frame's live `local_init_mask` across nested calls without
/// allocating a `ColdFrame`.
pub(in crate::bytecode) const CLEAN_SIMPLE_INIT_MASK_BITS: usize = u32::BITS as usize;
/// Number of low local slots indexed by `Bytecode::fast_received_index` for
/// direct received-upvalue lookup in `try_captured_cell_load`,
/// `resolve_local_upvalue_cell`, and `try_fast_call_local`.
pub(in crate::bytecode) const FAST_RECEIVED_INDEX_BITS: usize = 64;

#[inline(always)]
pub(in crate::bytecode) const fn encode_written_range_count(count: u8) -> u32 {
    let encoded = if count <= 2 {
        count as u32
    } else {
        WRITTEN_RANGE_COUNT_MANY
    };
    encoded << WRITTEN_RANGE_COUNT_SHIFT
}

/// Stack-scoped Phase-1 metadata sidecar for `entry_frame` when it carries a
/// `ColdFrame`, materialized `ActivationContext` owner, `root_env`, or
/// inline cell slice pointer alongside `EXEC_HAS_COLD_ENV`.
/// Dereferenced exclusively inside `vm::unchecked` and cleared from `ExecFrame`
/// on Phase-1 exit.
#[repr(C)]
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct EntryColdEnv {
    pub(in crate::bytecode) cold: *const super::vm::ColdFrame,
    pub(in crate::bytecode) promoted: *const super::vm::promoted_globals::PromotedGlobalsCache,
    pub(in crate::bytecode) owner: *const ActivationContext,
    pub(in crate::bytecode) root_env: *const ActivationContext,
    pub(in crate::bytecode) cells_ptr: *const Option<crate::function::BindingCell>,
}

#[inline(always)]
pub(in crate::bytecode) fn pack_exec_tail(
    written_ranges_hi: u64,
    aux_or_written: u32,
) -> *const EntryColdEnv {
    std::ptr::without_provenance((written_ranges_hi | u64::from(aux_or_written)) as usize)
}

/// Unified 64-byte `Copy` activation frame stored directly in
/// `FrameStorage::frames` for both Phase-1 in-dispatch execution and Phase-2
/// outer VM handling.
///
/// Field `tail` is strictly partitioned by flags:
/// - `EXEC_HAS_COLD_ENV != 0` (Phase-1 `entry_frame` only): live `*const EntryColdEnv`
///   with full stack provenance (restored on Phase-1 exit).
/// - `EXEC_HAS_COLD_ENV == 0 && HAS_INLINE_CELLS != 0` (during Phase 1): live
///   `*const Option<BindingCell>` into `FrameStorage::cells[cell_base]` (cleared to
///   `pack_exec_tail(0, NO_AUX)` on Phase-1 exit; `cell_base` persists in `prefix[3]`).
/// - `EXEC_HAS_COLD_ENV == 0 && HAS_INLINE_CELLS == 0`: `without_provenance` packed
///   `(written_ranges_hi | aux_or_written)`:
///   - `HAS_AUX != 0`: low 32 bits = side-table index into `FrameStorage::aux`.
///   - `(CLEAN_SIMPLE | EXEC_STATIC_ACTIVE) == CLEAN_SIMPLE`: low 32 bits = `local_init_mask as u32`.
///   - `EXEC_STATIC_ACTIVE != 0`: low 32 bits = `NO_AUX` (owned `prefix[0]`), caller `callee_slot`
///     (`< BORROWED_ANCESTOR_FLAG`), or `BORROWED_ANCESTOR_FLAG | delta` (ancestor `prefix[0]`).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct ExecFrame {
    pub(in crate::bytecode) regs_ptr: *mut Value,
    pub(in crate::bytecode) active_ptr: *mut super::vm::ActiveFrameCache,
    pub(in crate::bytecode) resume_pc: *const super::reg_code::RegInst,
    pub(in crate::bytecode) bytecode: *const Bytecode,
    pub(in crate::bytecode) realm: *const Realm,
    pub(in crate::bytecode) tail: *const EntryColdEnv,
    pub(crate) base: u32,
    pub(in crate::bytecode) pc: u32,
    pub(crate) flags: u32,
    pub(in crate::bytecode) width: u16,
    pub(in crate::bytecode) dst: u16,
}

const _: () = {
    assert!(std::mem::size_of::<ExecFrame>() == 64);
    assert!(std::mem::align_of::<ExecFrame>() == 8);
    assert!(std::mem::size_of::<usize>() == 8);
    assert!(std::mem::offset_of!(ExecFrame, regs_ptr) == 0);
    assert!(std::mem::offset_of!(ExecFrame, active_ptr) == 8);
    assert!(std::mem::offset_of!(ExecFrame, resume_pc) == 16);
    assert!(std::mem::offset_of!(ExecFrame, bytecode) == 24);
    assert!(std::mem::offset_of!(ExecFrame, realm) == 32);
    assert!(std::mem::offset_of!(ExecFrame, tail) == 40);
    assert!(std::mem::offset_of!(ExecFrame, base) == 48);
    assert!(std::mem::offset_of!(ExecFrame, pc) == 52);
    assert!(std::mem::offset_of!(ExecFrame, flags) == 56);
    assert!(std::mem::offset_of!(ExecFrame, width) == 60);
    assert!(std::mem::offset_of!(ExecFrame, dst) == 62);
};

impl ExecFrame {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn new(base: usize, width: usize, dst: u16, flags: u32) -> Self {
        Self {
            regs_ptr: std::ptr::null_mut(),
            active_ptr: std::ptr::null_mut(),
            resume_pc: std::ptr::null(),
            bytecode: std::ptr::null(),
            realm: std::ptr::null(),
            tail: pack_exec_tail(0, NO_AUX),
            base: base as u32,
            pc: 0,
            flags,
            width: width as u16,
            dst,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn aux_or_written(&self) -> u32 {
        debug_assert_eq!(self.flags & EXEC_HAS_COLD_ENV, 0);
        self.tail.addr() as u32
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_aux_or_written(&mut self, val: u32) {
        debug_assert_eq!(self.flags & EXEC_HAS_COLD_ENV, 0);
        let hi = (self.tail.addr() as u64) & !0xffff_ffff_u64;
        self.tail = pack_exec_tail(hi, val);
    }

    #[inline(always)]
    pub(in crate::bytecode) fn aux_idx(&self) -> u32 {
        if (self.flags & HAS_AUX) != 0 {
            self.aux_or_written()
        } else {
            NO_AUX
        }
    }

    #[inline(always)]
    pub(crate) fn clear_fast_captured_cells(&mut self) {
        self.flags &= !FAST_CAPTURED_CELLS;
    }
}

/// Rare side-table state for non-`CLEAN_SIMPLE` frames (`eval`, root scripts,
/// generators, `try`/`with`/closures) indexed by [`ExecFrame::aux_idx`].
#[derive(Default)]
pub(crate) struct FrameAux {
    pub(in crate::bytecode) program: Option<Rc<Bytecode>>,
    pub(in crate::bytecode) cold: Option<Box<super::vm::ColdFrame>>,
}

const OWNER_CHUNK_LEN: usize = 64;

/// 100%-safe lazy chunked storage for materialized `ActivationContext` owners
/// demanded via shared `&FrameStorage` (`ActivationBorrow::ensure`).
pub(crate) struct OwnerChunk {
    entries: [OnceCell<Box<ActivationContext>>; OWNER_CHUNK_LEN],
    next: OnceCell<Box<OwnerChunk>>,
}

impl Default for OwnerChunk {
    fn default() -> Self {
        Self {
            entries: std::array::from_fn(|_| OnceCell::new()),
            next: OnceCell::new(),
        }
    }
}

impl OwnerChunk {
    fn retained_bytes(&self) -> usize {
        let mut total = std::mem::size_of::<Self>();
        let mut cur = self;
        while let Some(next) = cur.next.get() {
            total = total.saturating_add(std::mem::size_of::<Self>());
            cur = next;
        }
        total
    }

    /// Reads the raw `ActivationContext` pointer at `idx` through `&mut self`
    /// so Phase-1 `EntryColdEnv::owner` and owner cleanup share a single root
    /// provenance under Miri Stacked Borrows.
    #[inline]
    pub(in crate::bytecode) fn get_entry_ptr(&mut self, idx: usize) -> *const ActivationContext {
        let mut chunk = self;
        let mut rem = idx;
        while rem >= OWNER_CHUNK_LEN {
            let Some(next) = chunk.next.get_mut() else {
                return std::ptr::null();
            };
            chunk = next;
            rem -= OWNER_CHUNK_LEN;
        }
        chunk.entries[rem]
            .get()
            .map_or(std::ptr::null(), |b| std::ptr::from_ref(&**b))
    }

    /// Drops any materialized `ActivationContext` owner at `idx` without
    /// allocating or touching the `OnceCell` outer wrapper.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn clear_entry(&mut self, idx: usize) {
        let mut chunk = self;
        let mut rem = idx;
        while rem >= OWNER_CHUNK_LEN {
            let Some(next) = chunk.next.get_mut() else {
                return;
            };
            chunk = next;
            rem -= OWNER_CHUNK_LEN;
        }
        let _ = chunk.entries[rem].take();
    }
}

pub(in crate::bytecode) const UNFLAGGED_OWNER_NONE: u32 = u32::MAX;
pub(in crate::bytecode) const UNFLAGGED_OWNER_MANY: u32 = u32::MAX - 1;

pub(crate) struct FrameStorage {
    pub(crate) registers: Vec<Value>,
    pub(crate) frames: Vec<ExecFrame>,
    pub(crate) cells: Vec<Option<crate::function::BindingCell>>,
    pub(in crate::bytecode) cell_top: usize,
    pub(crate) aux: Vec<Option<FrameAux>>,
    pub(crate) aux_free: Vec<u32>,
    pub(crate) owners: OnceCell<Box<OwnerChunk>>,
    unflagged_owner: Cell<u32>,
    pub(in crate::bytecode) poison: bool,
}

impl Default for FrameStorage {
    fn default() -> Self {
        Self {
            registers: Vec::new(),
            frames: Vec::new(),
            cells: Vec::new(),
            cell_top: 0,
            aux: Vec::new(),
            aux_free: Vec::new(),
            owners: OnceCell::new(),
            unflagged_owner: Cell::new(UNFLAGGED_OWNER_NONE),
            poison: false,
        }
    }
}
#[cold]
#[inline(never)]
fn owner_at_deep_cold(mut chunk: &OwnerChunk, mut rem: usize) -> Option<&ActivationContext> {
    while rem >= OWNER_CHUNK_LEN {
        chunk = chunk.next.get()?;
        rem -= OWNER_CHUNK_LEN;
    }
    chunk.entries[rem].get().map(|b| &**b)
}

#[inline(always)]
pub(in crate::bytecode) fn owner_at_in(
    owners: &OnceCell<Box<OwnerChunk>>,
    idx: usize,
) -> Option<&ActivationContext> {
    let chunk = owners.get()?;
    if idx < OWNER_CHUNK_LEN {
        chunk.entries[idx].get().map(|b| &**b)
    } else {
        owner_at_deep_cold(chunk, idx)
    }
}

impl FrameStorage {
    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.registers.capacity() * std::mem::size_of::<Value>()
            + self.frames.capacity() * std::mem::size_of::<ExecFrame>()
            + self.cells.capacity() * std::mem::size_of::<Option<crate::function::BindingCell>>()
            + self.aux.capacity() * std::mem::size_of::<Option<FrameAux>>()
            + self.aux_free.capacity() * std::mem::size_of::<u32>()
            + self.owners.get().map_or(0, |chunk| chunk.retained_bytes())
    }

    #[inline]
    pub(in crate::bytecode) fn reserve_cells(&mut self, needed: usize) {
        if self.cells.len() < needed {
            let target = needed.max(self.cells.len().saturating_add(64));
            self.cells.resize_with(target, || None);
        }
    }

    /// Releases inline captured cells owned by the frame at `base`, clearing
    /// `cells[cell_base..cell_base + count]` and `prefix[3]` before register
    /// teardown drops `prefix[0]`.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn release_inline_cells_for_frame(&mut self, base: usize) {
        let cell_base = unpack_inline_cell_base(&self.registers[base - PREFIX + 3]);
        let count = self.registers[base - PREFIX]
            .as_function()
            .and_then(|f| f.bytecode.as_deref())
            .and_then(|bc| bc.frame_template())
            .map_or(0, |tpl| tpl.cell_slots.len());
        let end = (cell_base + count).min(self.cells.len());
        for slot in &mut self.cells[cell_base..end] {
            *slot = None;
        }
        clear_slot(&mut self.registers[base - PREFIX + 3]);
        self.cell_top = self.cell_top.min(cell_base);
    }

    #[inline(always)]
    pub(crate) fn owner_at(&self, idx: usize) -> Option<&ActivationContext> {
        owner_at_in(&self.owners, idx)
    }

    #[inline(always)]
    pub(crate) fn has_unflagged_owner(&self) -> bool {
        self.unflagged_owner.get() != UNFLAGGED_OWNER_NONE
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn ensure_owner(
        &self,
        idx: usize,
        init: impl FnOnce() -> Box<ActivationContext>,
    ) -> &ActivationContext {
        let mut chunk = self.owners.get_or_init(Box::default);
        let mut rem = idx;
        while rem >= OWNER_CHUNK_LEN {
            chunk = chunk.next.get_or_init(Box::default);
            rem -= OWNER_CHUNK_LEN;
        }
        chunk.entries[rem].get_or_init(|| {
            let prev = self.unflagged_owner.get();
            if prev == UNFLAGGED_OWNER_NONE {
                let encoded = u32::try_from(idx)
                    .ok()
                    .filter(|&v| v < UNFLAGGED_OWNER_MANY)
                    .unwrap_or(UNFLAGGED_OWNER_MANY);
                self.unflagged_owner.set(encoded);
            } else if prev as usize != idx {
                self.unflagged_owner.set(UNFLAGGED_OWNER_MANY);
            }
            init()
        })
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn set_owner(&mut self, idx: usize, owner: Box<ActivationContext>) {
        self.frames[idx].flags = (self.frames[idx].flags | HAS_OWNER) & !EXEC_STATIC_ACTIVE;
        let _ = self.owners.get_or_init(Box::default);
        let mut chunk = self.owners.get_mut().expect("initialized owner chunk");
        let mut rem = idx;
        while rem >= OWNER_CHUNK_LEN {
            let _ = chunk.next.get_or_init(Box::default);
            chunk = chunk.next.get_mut().expect("initialized next owner chunk");
            rem -= OWNER_CHUNK_LEN;
        }
        chunk.entries[rem] = OnceCell::from(owner);
    }

    #[inline]
    pub(crate) fn owner_mut(&mut self, idx: usize) -> Option<&mut ActivationContext> {
        let chunk = self.owners.get_mut()?;
        if idx < OWNER_CHUNK_LEN {
            chunk.entries[idx].get_mut().map(|b| &mut **b)
        } else {
            Self::owner_mut_deep_cold(chunk, idx)
        }
    }

    #[cold]
    #[inline(never)]
    fn owner_mut_deep_cold(
        mut chunk: &mut OwnerChunk,
        mut rem: usize,
    ) -> Option<&mut ActivationContext> {
        while rem >= OWNER_CHUNK_LEN {
            chunk = chunk.next.get_mut()?;
            rem -= OWNER_CHUNK_LEN;
        }
        chunk.entries[rem].get_mut().map(|b| &mut **b)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn clear_owner(&mut self, idx: usize) {
        let Some(mut chunk) = self.owners.get_mut() else {
            return;
        };
        let mut rem = idx;
        while rem >= OWNER_CHUNK_LEN {
            let Some(next) = chunk.next.get_mut() else {
                return;
            };
            chunk = next;
            rem -= OWNER_CHUNK_LEN;
        }
        let _ = chunk.entries[rem].take();
    }

    /// Synchronizes any `HAS_OWNER` bits for owners lazily materialized through
    /// shared `&FrameStorage` (`ActivationBorrow::ensure`) before entering Phase 1.
    #[inline(always)]
    pub(in crate::bytecode) fn sync_unflagged_owners(&mut self) {
        let state = self.unflagged_owner.get();
        if state != UNFLAGGED_OWNER_NONE {
            self.sync_unflagged_owners_cold(state);
        }
    }

    #[cold]
    #[inline(never)]
    fn sync_unflagged_owners_cold(&mut self, state: u32) {
        self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
        if state != UNFLAGGED_OWNER_MANY {
            let idx = state as usize;
            if idx < self.frames.len() && self.owner_at(idx).is_some() {
                self.frames[idx].flags = (self.frames[idx].flags | HAS_OWNER) & !EXEC_STATIC_ACTIVE;
            }
            return;
        }
        let Some(mut chunk) = self.owners.get() else {
            return;
        };
        let len = self.frames.len();
        let mut base = 0_usize;
        while base < len {
            let count = (len - base).min(OWNER_CHUNK_LEN);
            for offset in 0..count {
                if chunk.entries[offset].get().is_some() {
                    let idx = base + offset;
                    self.frames[idx].flags =
                        (self.frames[idx].flags | HAS_OWNER) & !EXEC_STATIC_ACTIVE;
                }
            }
            base += OWNER_CHUNK_LEN;
            let Some(next) = chunk.next.get() else {
                break;
            };
            chunk = next;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn aux_ref(&self, aux_idx: u32) -> Option<&FrameAux> {
        if aux_idx == NO_AUX {
            None
        } else {
            self.aux[aux_idx as usize].as_ref()
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn aux_mut(&mut self, aux_idx: u32) -> Option<&mut FrameAux> {
        if aux_idx == NO_AUX {
            None
        } else {
            self.aux[aux_idx as usize].as_mut()
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn frame_program(&self, idx: usize) -> Option<&Bytecode> {
        self.aux_ref(self.frames[idx].aux_idx())
            .and_then(|a| a.program.as_deref())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn frame_program_rc(&self, idx: usize) -> Option<&Rc<Bytecode>> {
        self.aux_ref(self.frames[idx].aux_idx())
            .and_then(|a| a.program.as_ref())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn frame_cold(&self, idx: usize) -> Option<&super::vm::ColdFrame> {
        self.aux_ref(self.frames[idx].aux_idx())
            .and_then(|a| a.cold.as_deref())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn frame_cold_mut(
        &mut self,
        idx: usize,
    ) -> Option<&mut super::vm::ColdFrame> {
        let aux_idx = self.frames[idx].aux_idx();
        self.aux_mut(aux_idx).and_then(|a| a.cold.as_deref_mut())
    }

    #[cold]
    #[inline(never)]
    fn ensure_frame_aux(&mut self, idx: usize) -> &mut FrameAux {
        let existing = self.frames[idx].aux_idx();
        let slot = if existing != NO_AUX {
            existing as usize
        } else if let Some(free) = self.aux_free.pop() {
            self.aux[free as usize] = Some(FrameAux::default());
            self.frames[idx].set_aux_or_written(free);
            self.frames[idx].flags = (self.frames[idx].flags | HAS_AUX) & !EXEC_STATIC_ACTIVE;
            free as usize
        } else {
            let slot = self.aux.len();
            self.aux.push(Some(FrameAux::default()));
            self.frames[idx].set_aux_or_written(slot as u32);
            self.frames[idx].flags = (self.frames[idx].flags | HAS_AUX) & !EXEC_STATIC_ACTIVE;
            slot
        };
        self.aux[slot].as_mut().expect("allocated frame aux")
    }

    pub(in crate::bytecode) fn set_frame_program(
        &mut self,
        idx: usize,
        program: Option<Rc<Bytecode>>,
    ) {
        if let Some(rc) = program {
            let bc_ptr = Rc::as_ptr(&rc);
            self.frames[idx].bytecode = bc_ptr;
            self.ensure_frame_aux(idx).program = Some(rc);
        } else {
            self.frames[idx].bytecode = std::ptr::null();
            let aux_idx = self.frames[idx].aux_idx();
            if let Some(aux) = self.aux_mut(aux_idx) {
                aux.program = None;
            }
        }
    }

    pub(in crate::bytecode) fn set_frame_cold(
        &mut self,
        idx: usize,
        cold: Option<Box<super::vm::ColdFrame>>,
    ) {
        if let Some(cold) = cold {
            self.ensure_frame_aux(idx).cold = Some(cold);
        } else {
            let aux_idx = self.frames[idx].aux_idx();
            if let Some(aux) = self.aux_mut(aux_idx) {
                aux.cold = None;
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn release_aux(&mut self, aux_idx: u32) -> FrameAux {
        let slot = aux_idx as usize;
        let aux = self.aux[slot].take().expect("live frame aux");
        if slot + 1 == self.aux.len() {
            self.aux.pop();
            while self.aux.last().is_some_and(Option::is_none) {
                self.aux.pop();
            }
            if self.aux.is_empty() {
                self.aux_free.clear();
            } else {
                let new_len = self.aux.len();
                self.aux_free.retain(|&i| (i as usize) < new_len);
            }
        } else {
            self.aux_free.push(aux_idx);
        }
        aux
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
        // Grow with modest headroom strictly outside any fast segment
        // (Invariant B7) so nested in-dispatch calls do not repeatedly exit on
        // `regs_end` during call-stack ramp-up.
        let target = needed.max(self.registers.len().saturating_add(256));
        self.registers.resize(target, Value::undefined());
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
        _argc: usize,
        dst: u16,
        mut flags: u32,
    ) -> Result<(), RuntimeError> {
        if width > usize::from(u16::MAX) {
            return Err(stack_limit());
        }
        if (flags & ROOT_FULL_ENV) == 0
            && let Some(caller) = self.frames.last()
            && dst != crate::bytecode::reg_code::NO_REG
            && dst >= caller.width
        {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "frame return register {dst} out of bounds for caller width {}",
                    caller.width
                ),
            });
        }
        let start = self
            .frames
            .last()
            .map_or(0, |f| f.base as usize + usize::from(f.width));
        let base = start.checked_add(PREFIX).ok_or_else(stack_limit)?;
        self.reserve(base.checked_add(width).ok_or_else(stack_limit)?)?;
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[start..base + width] {
                assert!(
                    value.is_undefined() || poisoned(value),
                    "released register poison changed"
                );
                *value = Value::undefined();
            }
        }
        store_slot(&mut self.registers[start], callee);
        if receiver.is_undefined() {
            std::mem::forget(receiver);
        } else {
            flags |= RECEIVER;
            store_slot(&mut self.registers[start + 1], receiver);
        }
        let mut flags = if let Some(target) = target {
            store_slot(&mut self.registers[start + 2], target);
            flags | TARGET
        } else {
            flags
        };
        let (bc_ptr, realm_ptr) = if let Some(f) = self.registers[start].as_function() {
            if f.lexical_this {
                flags |= LEXICAL_THIS;
            }
            (
                f.bytecode
                    .as_deref()
                    .map_or(std::ptr::null(), |bc| bc as *const Bytecode),
                f.creation_realm() as *const Realm,
            )
        } else {
            (std::ptr::null(), std::ptr::null())
        };
        let mut frame = ExecFrame::new(base, width, dst, flags);
        frame.bytecode = bc_ptr;
        frame.realm = realm_ptr;
        self.frames.push(frame);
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
        _argc: usize,
        dst: u16,
        mut flags: u32,
        written: u32,
        lexical_this: bool,
    ) -> Result<usize, RuntimeError> {
        if width > usize::from(u16::MAX) {
            return Err(stack_limit());
        }
        if let Some(caller) = self.frames.last()
            && dst != crate::bytecode::reg_code::NO_REG
            && dst >= caller.width
        {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "frame return register {dst} out of bounds for caller width {}",
                    caller.width
                ),
            });
        }
        let start = self
            .frames
            .last()
            .map_or(0, |f| f.base as usize + usize::from(f.width));
        let base = start.checked_add(PREFIX).ok_or_else(stack_limit)?;
        self.reserve(base.checked_add(width).ok_or_else(stack_limit)?)?;
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[start..base + width] {
                assert!(
                    value.is_undefined() || poisoned(value),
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
        if receiver.is_undefined() {
            std::mem::forget(receiver);
        } else {
            flags |= RECEIVER;
            // Fresh prefix[1] is guaranteed `Value::Undefined` (see invariant above).
            store_into_undefined_slot(&mut self.registers[start + 1], receiver);
        }
        let mut flags = if let Some(target) = target {
            // Fresh prefix[2] is guaranteed `Value::Undefined` (see invariant above).
            store_into_undefined_slot(&mut self.registers[start + 2], target);
            flags | TARGET
        } else {
            flags
        };
        if lexical_this {
            flags |= LEXICAL_THIS;
        }
        let (bc_ptr, realm_ptr, active_ptr, written_ranges_hi, extra_flags) = if let Some(f) =
            self.registers[start].as_function()
        {
            let bc = f.bytecode.as_deref();
            let (wr_hi, wrc, act_ptr, act_flag) = bc.and_then(|b| b.frame_template()).map_or(
                (0_u64, 0_u32, std::ptr::null_mut(), 0_u32),
                |tpl| {
                    let (act_ptr, act_flag) =
                        if (flags & (CLEAN_SIMPLE | TARGET | HAS_AUX | HAS_OWNER)) == CLEAN_SIMPLE
                            && tpl.static_active_base()
                        {
                            let src = if (flags & DIRECT_MUTABLE_UPVALUES) != 0
                                && f.has_initialized_mutable_upvalues()
                            {
                                &tpl.clean_active_init_mutable
                            } else {
                                &tpl.clean_active
                            };
                            (std::ptr::from_ref(src).cast_mut(), EXEC_STATIC_ACTIVE)
                        } else {
                            (std::ptr::null_mut(), 0)
                        };
                    (
                        tpl.written_ranges_hi,
                        encode_written_range_count(tpl.written_range_count),
                        act_ptr,
                        act_flag,
                    )
                },
            );
            (
                bc.map_or(std::ptr::null(), |b| b as *const Bytecode),
                f.creation_realm() as *const Realm,
                act_ptr,
                wr_hi,
                wrc | act_flag,
            )
        } else {
            (
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                0_u64,
                0_u32,
            )
        };
        let mut frame = ExecFrame::new(base, width, dst, flags | extra_flags);
        let aux_or_written = if (extra_flags & EXEC_STATIC_ACTIVE) != 0 {
            NO_AUX
        } else {
            written
        };
        frame.tail = pack_exec_tail(written_ranges_hi, aux_or_written);
        frame.bytecode = bc_ptr;
        frame.realm = realm_ptr;
        frame.active_ptr = active_ptr;
        self.frames.push(frame);
        Ok(base)
    }

    pub(crate) fn unwind(&mut self) {
        // On abrupt exit any opcode may have staged an owning temporary.
        let end = self
            .frames
            .last()
            .map_or(0, |f| f.base as usize + usize::from(f.width));
        for value in &mut self.registers[..end] {
            crate::value::teardown::clear_value(value);
        }
        for cell in &mut self.cells[..self.cell_top] {
            *cell = None;
        }
        self.cell_top = 0;
        self.frames.clear();
        self.aux.clear();
        self.aux_free.clear();
        let _ = self.owners.take();
        self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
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
        // Release inline cells BEFORE clearing register prefixes so `prefix[0]`
        // and `prefix[3]` remain readable.
        for idx in (boundary_depth..self.frames.len()).rev() {
            if (self.frames[idx].flags & HAS_INLINE_CELLS) != 0 {
                let base = self.frames[idx].base as usize;
                self.release_inline_cells_for_frame(base);
            }
        }
        let keep_end = if boundary_depth == 0 {
            0
        } else {
            let f = &self.frames[boundary_depth - 1];
            f.base as usize + usize::from(f.width)
        };
        let top_end = self
            .frames
            .last()
            .map_or(keep_end, |f| f.base as usize + usize::from(f.width));
        for value in &mut self.registers[keep_end..top_end] {
            crate::value::teardown::clear_value(value);
        }
        if cfg!(debug_assertions) && self.poison {
            for value in &mut self.registers[keep_end..top_end] {
                *value = poison_value();
            }
        }
        let has_owners = self.owners.get().is_some();
        while self.frames.len() > boundary_depth {
            let idx = self.frames.len() - 1;
            let frame = self.frames.pop().expect("frame above boundary");
            let aux_idx = frame.aux_idx();
            if aux_idx != NO_AUX {
                let aux = self.release_aux(aux_idx);
                if let Some(cold) = aux.cold {
                    general.put_cold(cold);
                }
            }
            if has_owners {
                self.clear_owner(idx);
                if self.unflagged_owner.get() as usize == idx {
                    self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
                }
            }
        }
        if boundary_depth == 0 {
            for cell in &mut self.cells[..self.cell_top] {
                *cell = None;
            }
            self.cell_top = 0;
            self.aux.clear();
            self.aux_free.clear();
            let _ = self.owners.take();
            self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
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
    pub(in crate::bytecode) fn pop_header(&mut self) -> (ExecFrame, Option<FrameAux>) {
        let idx = self.frames.len() - 1;
        let frame = self.frames.pop().expect("current frame");
        let base = frame.base as usize;
        if (frame.flags & HAS_INLINE_CELLS) != 0 {
            self.release_inline_cells_for_frame(base);
        }
        clear_slot(&mut self.registers[base - PREFIX]);
        if frame.flags & RECEIVER != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 1]);
        }
        if frame.flags & TARGET != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 2]);
        }
        if cfg!(debug_assertions) && self.poison {
            for slot in &mut self.registers[base - PREFIX..base] {
                assert!(slot.is_undefined(), "unrecorded prefix write");
                *slot = poison_value();
            }
        }
        if ((frame.flags & HAS_OWNER) != 0 || self.has_unflagged_owner())
            && self.owners.get().is_some()
        {
            self.clear_owner(idx);
            if self.unflagged_owner.get() as usize == idx {
                self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
            }
        }
        let aux_idx = frame.aux_idx();
        let aux = if aux_idx != NO_AUX {
            Some(self.release_aux(aux_idx))
        } else {
            None
        };
        (frame, aux)
    }

    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        let active_end = self
            .frames
            .last()
            .map_or(0, |f| f.base as usize + usize::from(f.width));
        for value in &self.registers[..active_end] {
            visitor.visit_value(value);
        }
        for cell in self.cells[..self.cell_top].iter().flatten() {
            visitor.visit_binding_cell(cell);
        }
        debug_assert!(
            self.registers[active_end..]
                .iter()
                .all(|v| v.is_undefined() || poisoned(v)),
            "released register slot held a live value during GC visit"
        );
        let has_owners = self.owners.get().is_some();
        for (idx, frame) in self.frames.iter().enumerate() {
            if let Some(aux) = self.aux_ref(frame.aux_idx()) {
                if let Some(program) = &aux.program {
                    visitor.visit_bytecode(program);
                }
                if let Some(cold) = &aux.cold {
                    cold.visit_gc_edges(visitor);
                }
            }
            if has_owners && let Some(owner) = self.owner_at(idx) {
                owner.visit_gc_edges(visitor);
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
    Value::debug_poison()
}
fn poisoned(value: &Value) -> bool {
    value.is_debug_poison()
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

#[cfg_attr(not(debug_assertions), inline(always))]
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
            assert!(slot.is_undefined(), "unrecorded register write");
            *slot = poison_value();
        }
    }
}
impl FrameStorage {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn pop(&mut self) -> u32 {
        u32::from(self.pop_header().0.dst)
    }

    #[cold]
    #[inline(never)]
    fn pop_clean_simple_cold(&mut self, frame: ExecFrame, idx: usize) -> u32 {
        if ((frame.flags & HAS_OWNER) != 0 || self.has_unflagged_owner())
            && self.owners.get().is_some()
        {
            self.clear_owner(idx);
            if self.unflagged_owner.get() as usize == idx {
                self.unflagged_owner.set(UNFLAGGED_OWNER_NONE);
            }
        }
        let aux_idx = frame.aux_idx();
        if aux_idx != NO_AUX {
            let _ = self.release_aux(aux_idx);
        }
        u32::from(frame.dst)
    }

    /// Pops a `CLEAN_SIMPLE` `ExecFrame` (`Copy` — zero drop glue!) without
    /// touching `aux` or `owners` on the hot path.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn pop_clean_simple(&mut self) -> u32 {
        let idx = self.frames.len() - 1;
        let frame = self.frames.pop().expect("current frame");
        let base = frame.base as usize;
        if (frame.flags & HAS_INLINE_CELLS) != 0 {
            self.release_inline_cells_for_frame(base);
        }
        clear_slot(&mut self.registers[base - PREFIX]);
        if frame.flags & RECEIVER != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 1]);
        }
        if frame.flags & TARGET != 0 {
            clear_slot(&mut self.registers[base - PREFIX + 2]);
        }
        if cfg!(debug_assertions) && self.poison {
            for slot in &mut self.registers[base - PREFIX..base] {
                assert!(slot.is_undefined(), "unrecorded prefix write");
                *slot = poison_value();
            }
        }
        if (frame.flags & HAS_AUX) == 0 && self.owners.get().is_none() {
            u32::from(frame.dst)
        } else {
            self.pop_clean_simple_cold(frame, idx)
        }
    }
}

/// Clones a [`Value`] inline on the 8-byte word (no-op for primitives;
/// single `strong += 1` bump for heap pointers).
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn clone_value_fast(value: &Value) -> Value {
    value.clone()
}

/// Drops a [`Value`] inline on the 8-byte word (no-op for primitives;
/// `strong -= 1` + cold `drop_erased_header` for heap pointers).
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn drop_value_fast(value: Value) {
    drop(value);
}

/// Overwrites `dst` with `value`, writing `value` first so `dst`/`value` are
/// dead before any replaced heap value drops.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_slot(dst: &mut Value, value: Value) {
    let old = std::mem::replace(dst, value);
    drop(old);
}

/// Writes an `f64` into `dst`, writing the number first before dropping any
/// replaced heap value.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_number_slot(dst: &mut Value, number: f64) {
    let old = std::mem::replace(dst, Value::number(number));
    drop(old);
}

/// Writes an `f64` into `dst` using a loop-pinned
/// [`crate::value::DoubleOffset`], writing the number first before dropping
/// any replaced heap value.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_number_slot_pinned(
    dst: &mut Value,
    number: f64,
    off: crate::value::DoubleOffset,
) {
    let old = std::mem::replace(dst, Value::number_pinned(number, off));
    drop(old);
}

/// Writes a `bool` into `dst`, writing the boolean first before dropping any
/// replaced heap value.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_bool_slot(dst: &mut Value, value: bool) {
    let old = std::mem::replace(dst, Value::boolean(value));
    drop(old);
}

/// Copies a source value into `dst` directly on the 8-byte word without
/// unboxing/reboxing numbers or calling out-of-line tag switches.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn copy_value_into_slot(dst: &mut Value, src: &Value) {
    let old = std::mem::replace(dst, src.clone());
    drop(old);
}

/// Copies `regs[src]` into `regs[dst]` directly on the 8-byte word.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn copy_reg_slot_fast(regs: &mut [Value], dst: usize, src: usize) {
    let cloned = regs[src].clone();
    let old = std::mem::replace(&mut regs[dst], cloned);
    drop(old);
}

/// Single-argument cold drop sink for non-tail slot clears/overwrites in
/// `run_frame_dispatch` when a replaced slot holds a heap value, keeping
/// secondary drops from duplicating `drop_erased_header` expansions or
/// spilling live arm temporaries.
#[cold]
#[inline(never)]
pub(crate) fn drop_heap_value_cold(old: Value) {
    drop(old);
}

/// Drops `old` out of line via [`drop_heap_value_cold`] only when it owns a
/// heap allocation; non-heap primitives/numbers fold to a no-op with zero call.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn drop_value_cold_if_heap(old: Value) {
    if old.is_heap_value() {
        drop_heap_value_cold(old);
    } else {
        std::mem::forget(old);
    }
}

/// Resets `dst` to `undefined`, routing any replaced heap value through
/// [`drop_heap_value_cold`] so non-tail clears inside `run_frame_dispatch` do
/// not emit separate `drop_erased_header` call sites.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn clear_slot_cold(dst: &mut Value) {
    let old = std::mem::replace(dst, Value::undefined());
    drop_value_cold_if_heap(old);
}

/// Stores `value` into `dst`, routing any replaced heap value through
/// [`drop_heap_value_cold`] so hot register-load helpers targeting mostly
/// `Undefined`/primitive slots avoid an inline `drop_erased_header` block.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn store_slot_cold_drop(dst: &mut Value, value: Value) {
    let old = std::mem::replace(dst, value);
    drop_value_cold_if_heap(old);
}

/// Resets `dst` to `undefined`, writing `undefined` first before dropping any
/// replaced heap value.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn clear_slot(dst: &mut Value) {
    let old = std::mem::replace(dst, Value::undefined());
    drop(old);
}

/// Stores `value` into a register slot guaranteed to hold `Value::Undefined`,
/// skipping the replaced slot's heap check.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn store_into_undefined_slot(dst: &mut Value, value: Value) {
    let old = std::mem::replace(dst, value);
    debug_assert!(
        old.is_undefined(),
        "store_into_undefined_slot requires an Undefined slot"
    );
    std::mem::forget(old);
}

#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn discard(value: Value) {
    drop(value);
}

/// Receiver coercion when the caller already proved `uses_this && !function.lexical_this`.
#[cfg_attr(not(debug_assertions), inline(always))]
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
#[cfg_attr(not(debug_assertions), inline(always))]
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
        assert!(storage.registers.iter().all(|v| v.is_undefined()));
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
        let make_tracked = || {
            let rc = crate::value::BigIntRef::new(num_bigint::BigInt::from(123456));
            let weak = rc.downgrade();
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

        // clone_value_fast preserves Boolean, Null, Undefined, and heap Rc
        let (heap, weak) = make_tracked();
        assert_eq!(
            clone_value_fast(&Value::boolean(true)),
            Value::boolean(true)
        );
        assert_eq!(clone_value_fast(&Value::null()), Value::null());
        assert_eq!(clone_value_fast(&Value::undefined()), Value::undefined());
        let cloned = clone_value_fast(&heap);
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

    #[test]
    fn visit_gc_edges_skips_released_poisoned_register_slots() {
        let mut root = crate::context::HostRoot::script();
        root.runtime.binding_debug.poison = true;
        // Nested helper call inside the generator pops and poisons slots above
        // the suspended generator frame; GC cycle sweep must walk only active
        // slots and still collect the suspended generator's object cycle.
        let program = qjs_parser::parse_script(
            "function helper(x) { let a = x + 1; return a; }\n\
             function* g() {\n\
                 let held = { selfRef: null };\n\
                 held.selfRef = held;\n\
                 let n = helper(41);\n\
                 yield n;\n\
                 return held;\n\
             }\n\
             let it = g();\n\
             it.next().value;",
        )
        .expect("script parses");
        let code = crate::compile_script(&program).expect("script compiles");
        let value = crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("generator evaluates");
        assert_eq!(value, Value::number(42.0));
        let group = root
            .activation
            .realm()
            .atoms()
            .runtime_group_if_live()
            .unwrap();
        let _ = crate::gc::collect_cycles_and_sweep(&group);
        drop(group);
        drop(root);
    }

    fn eval_script(src: &str) -> Value {
        let mut root = crate::context::HostRoot::script();
        let script = qjs_parser::parse_script(src).expect("parses");
        let code = crate::compile_script(&script).expect("compiles");
        crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("evaluates")
    }

    fn push_undef(storage: &mut FrameStorage, width: usize, dst: u16, flags: u32) {
        storage
            .push(
                Value::undefined(),
                Value::undefined(),
                None,
                width,
                0,
                dst,
                flags,
            )
            .expect("push");
    }

    #[test]
    fn pop_clean_simple_fast_and_cold_drop_paths() {
        let mut storage = FrameStorage::default();
        push_undef(&mut storage, 2, 7, CLEAN_SIMPLE);
        assert_eq!(storage.pop_clean_simple(), 7);
        assert!(storage.frames.is_empty());

        // Non-empty `program` field must take the cold drop path and release the Rc.
        let program = qjs_parser::parse_script("1 + 2;").expect("script parses");
        let bc = Rc::new(crate::compile_script(&program).expect("script compiles"));
        push_undef(&mut storage, 2, 9, CLEAN_SIMPLE);
        let top_idx = storage.frames.len() - 1;
        storage.set_frame_program(top_idx, Some(Rc::clone(&bc)));
        assert_eq!(Rc::strong_count(&bc), 2);
        assert_eq!(storage.pop_clean_simple(), 9);
        assert_eq!(Rc::strong_count(&bc), 1);
    }

    #[test]
    fn push_and_push_clean_direct_leaf_validate_caller_dst_bounds() {
        let mut storage = FrameStorage::default();
        push_undef(
            &mut storage,
            3,
            crate::bytecode::reg_code::NO_REG,
            ROOT_FULL_ENV,
        );
        // Caller width is 3: dst == 3 must be rejected by both push methods.
        assert!(
            storage
                .push(Value::undefined(), Value::undefined(), None, 2, 0, 3, 0)
                .is_err()
        );
        assert!(
            storage
                .push_clean_direct_leaf(
                    Value::undefined(),
                    Value::undefined(),
                    None,
                    2,
                    0,
                    3,
                    CLEAN_SIMPLE,
                    0,
                    false,
                )
                .is_err()
        );
        // Valid dst (< 3) and NO_REG must succeed.
        storage
            .push_clean_direct_leaf(
                Value::undefined(),
                Value::undefined(),
                None,
                2,
                0,
                2,
                CLEAN_SIMPLE,
                0,
                false,
            )
            .expect("in-bounds dst");
        assert_eq!(storage.pop_clean_simple(), 2);
        push_undef(&mut storage, 2, crate::bytecode::reg_code::NO_REG, 0);
        let _ = storage.pop_header();
        let _ = storage.pop_header();
    }

    #[test]
    fn release_aux_out_of_lifo_trims_dangling_free_indices() {
        let mut storage = FrameStorage::default();
        let script = qjs_parser::parse_script("1;").expect("parses");
        let bc = Rc::new(crate::compile_script(&script).expect("compiles"));
        for _ in 0..3 {
            push_undef(&mut storage, 2, crate::bytecode::reg_code::NO_REG, 0);
            let idx = storage.frames.len() - 1;
            storage.set_frame_program(idx, Some(Rc::clone(&bc)));
        }
        assert_eq!(storage.aux.len(), 3);
        // Release slot 1 (non-tail -> pushed to aux_free), then release slot 2
        // (tail -> trims both 2 and 1 from aux while slot 0 remains live).
        let aux1 = storage.frames[1].aux_idx();
        let aux2 = storage.frames[2].aux_idx();
        let _ = storage.release_aux(aux1);
        let _ = storage.release_aux(aux2);
        assert_eq!(storage.aux.len(), 1);
        assert!(storage.aux_free.is_empty());

        // Subsequent aux allocation must not pop a stale OOB index from aux_free.
        storage.frames[1].set_aux_or_written(NO_AUX);
        storage.set_frame_program(1, Some(Rc::clone(&bc)));
        assert_eq!(storage.aux.len(), 2);
        storage.frames[2].set_aux_or_written(NO_AUX);
        storage.unwind();
    }

    #[test]
    fn sync_unflagged_owners_handles_single_and_multi_chunk_linearly() {
        let (_runtime, activation) = crate::context::HostRoot::script().into_parts();
        let creation = activation.creation_context().clone();
        let mut storage = FrameStorage::default();
        let depth = OWNER_CHUNK_LEN * 3 + 5;
        for _ in 0..depth {
            push_undef(
                &mut storage,
                1,
                crate::bytecode::reg_code::NO_REG,
                CLEAN_SIMPLE | EXEC_STATIC_ACTIVE,
            );
        }
        // Single unflagged owner -> O(1) fast path.
        let single_idx = OWNER_CHUNK_LEN + 3;
        let _ = storage.ensure_owner(single_idx, || {
            Box::new(ActivationContext::new(
                creation.clone(),
                ExecutionMode::Function,
            ))
        });
        assert!(storage.has_unflagged_owner());
        storage.sync_unflagged_owners();
        assert!(!storage.has_unflagged_owner());
        assert_ne!(storage.frames[single_idx].flags & HAS_OWNER, 0);
        assert_eq!(storage.frames[single_idx].flags & EXEC_STATIC_ACTIVE, 0);
        assert_eq!(storage.frames[0].flags & HAS_OWNER, 0);

        // Multiple unflagged owners spanning multiple chunks -> single O(len) pass.
        let multi = [0, OWNER_CHUNK_LEN - 1, OWNER_CHUNK_LEN * 2 + 7, depth - 1];
        for &idx in &multi {
            let _ = storage.ensure_owner(idx, || {
                Box::new(ActivationContext::new(
                    creation.clone(),
                    ExecutionMode::Function,
                ))
            });
        }
        storage.sync_unflagged_owners();
        assert!(!storage.has_unflagged_owner());
        for &idx in &multi {
            assert_ne!(storage.frames[idx].flags & HAS_OWNER, 0);
            assert_eq!(storage.frames[idx].flags & EXEC_STATIC_ACTIVE, 0);
        }
        assert_eq!(storage.frames[1].flags & HAS_OWNER, 0);
        storage.unwind();

        // End-to-end recursion calling `Function('return 1')()` exercises lazy owner sync.
        let val = eval_script(
            "function rec(n) { if (n <= 0) return 0; return Function('return 1')() + rec(n - 1); } rec(150);",
        );
        assert_eq!(val, Value::number(150.0));
    }

    #[test]
    fn unwind_to_clears_stale_unflagged_owner_before_frame_slot_reuse() {
        let val = eval_script(
            "let dup = 1;\n\
             function mapFn() { (0, eval)('var dup = 2;'); }\n\
             function retFn() { var t = typeof totallyUndeclaredVar; return { value: t, done: true }; }\n\
             var iter = {};\n\
             iter[Symbol.iterator] = function() { return this; };\n\
             iter.next = function() { return { value: 1, done: false }; };\n\
             iter.return = retFn;\n\
             let caught = '';\n\
             try { Array.from(iter, mapFn); } catch (e) { caught = e.name; }\n\
             caught;",
        );
        assert_eq!(val, Value::string_from_utf8("SyntaxError"));
    }
}
