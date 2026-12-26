//! A shared declarative location and its immutable declaration metadata.
//!
//! State and value have one owner; every captured route retains this same Rc.
//! Initialization and assignment are distinct operations, and failed writes
//! leave the state unchanged. No storage borrow may survive a JS callback.

use super::{
    BindingId, BindingKind, BindingMeta, BindingMetaRef, BindingMetadata, InitPolicy, LocalSlot,
    WritePolicy,
};
use crate::value::EncodedNumber;
use crate::{RuntimeError, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[inline(always)]
fn state_and_cached(value: Value) -> (BindingState, Option<EncodedNumber>) {
    if let Some(encoded) = value.as_encoded_number() {
        std::mem::forget(value);
        (BindingState::CachedNumber, Some(encoded))
    } else {
        (BindingState::Initialized(value), None)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum BindingState {
    Uninitialized,
    InvalidatedObjectRoute,
    /// Initialized JS `Number` whose authoritative pre-encoded canonical value
    /// lives in `CellStorage::cached_number` (invariant:
    /// `cached_number.is_some()` iff `state` is `CachedNumber`). Allows
    /// lock-free numeric reads, writes, and updates without borrowing `state`.
    CachedNumber,
    Initialized(Value),
    LazyArguments(Rc<crate::function::LazyArguments>),
}

struct CellStorage {
    meta: BindingMetaRef,
    cached_number: Cell<Option<EncodedNumber>>,
    invalidated: Cell<bool>,
    /// Non-zero tag derived from the owning `RealmState::uid` while this cell
    /// is an active non-lexical entry in that realm's global binding table;
    /// `0` for all local, lexical, module, and invalidated/removed cells.
    /// Lives in the padding between `invalidated` and `gc_slot` (0 extra bytes).
    realm_binding_tag: Cell<u16>,
    gc_slot: Cell<u32>,
    state: RefCell<BindingState>,
}

/// Non-zero 16-bit tag for a `RealmState::uid`, reserving `0` for non-realm cells.
#[inline(always)]
pub(crate) const fn realm_binding_tag_for_uid(uid: u64) -> u16 {
    let low = uid as u16;
    if low == 0 { 1 } else { low }
}

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = assert!(std::mem::size_of::<CellStorage>() <= 56);

#[derive(Clone)]
pub(crate) struct BindingCell(Rc<CellStorage>);

impl BindingMetaRef {
    pub(crate) fn dynamic(name: String, mutable: bool, deletable: bool) -> Self {
        Self {
            owner: Rc::new(BindingMetadata(
                vec![BindingMeta {
                    id: BindingId(0),
                    name,
                    kind: BindingKind::Var,
                    mutable,
                    strict_write: if mutable {
                        WritePolicy::Mutable
                    } else {
                        WritePolicy::Throw
                    },
                    deletable,
                    initialization: InitPolicy::Undefined,
                    slot: LocalSlot(0),
                }]
                .into_boxed_slice(),
            )),
            id: BindingId(0),
        }
    }
}

impl BindingMetaRef {
    pub(crate) fn function_name(name: String) -> Self {
        let mut meta = Self::dynamic(name, false, false).owner[0].clone();
        meta.kind = BindingKind::FunctionName;
        meta.strict_write = WritePolicy::IgnoreSloppy;
        meta.initialization = InitPolicy::Uninitialized;
        Self {
            owner: Rc::new(BindingMetadata(vec![meta].into_boxed_slice())),
            id: BindingId(0),
        }
    }
}

impl BindingCell {
    #[cfg(test)]
    pub(crate) fn new(value: Value) -> Self {
        Self::with_metadata(
            BindingMetaRef::dynamic(String::new(), true, false),
            Some(value),
        )
    }

    #[cfg(test)]
    pub(crate) fn undefined() -> Self {
        Self::new(Value::undefined())
    }

    pub(crate) fn with_metadata(meta: BindingMetaRef, value: Option<Value>) -> Self {
        crate::diagnostics::count!(binding_cell_allocations);
        let (state, cached) = match value {
            Some(v) => state_and_cached(v),
            None => (BindingState::Uninitialized, None),
        };
        Self(Rc::new(CellStorage {
            meta,
            cached_number: Cell::new(cached),
            invalidated: Cell::new(false),
            realm_binding_tag: Cell::new(0),
            gc_slot: Cell::new(crate::value::heap_rc::GC_SLOT_UNVISITED),
            state: RefCell::new(state),
        }))
    }

    #[inline]
    pub(crate) fn needs_iterative_teardown(&self) -> bool {
        if Rc::strong_count(&self.0) != 1 {
            return false;
        }
        match &*self.0.state.borrow() {
            BindingState::Initialized(value) => value.is_object(),
            BindingState::LazyArguments(lazy) => Rc::strong_count(lazy) == 1,
            BindingState::Uninitialized
            | BindingState::InvalidatedObjectRoute
            | BindingState::CachedNumber => false,
        }
    }

    #[inline]
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(storage) = Rc::into_inner(self.0) {
            match storage.state.into_inner() {
                BindingState::Initialized(mut value) => {
                    crate::value::teardown::defer_if_last(&mut value, pending);
                }
                BindingState::LazyArguments(lazy) => {
                    if let Some(lazy) = Rc::into_inner(lazy) {
                        lazy.release_into(pending);
                    }
                }
                BindingState::Uninitialized
                | BindingState::InvalidatedObjectRoute
                | BindingState::CachedNumber => {}
            }
        }
    }

    /// Validate a compiler-selected route once while linking the closure.
    /// Observing an initialized state is necessary, but never supplies the proof.
    pub(crate) fn validates_initialized_mutable(&self, name: &str) -> bool {
        let meta = self.metadata();
        meta.strict_write == WritePolicy::InitializedMutable
            && !meta.deletable
            && meta.name == name
            && meta.mutable
            && matches!(meta.kind, BindingKind::Var | BindingKind::Parameter)
            && matches!(
                *self.0.state.borrow(),
                BindingState::CachedNumber | BindingState::Initialized(_)
            )
    }

    /// Only a statically selected, link-validated capture may call this operation.
    /// When the cell already holds a `CachedNumber` and `value` is a number, the
    /// write completes lock-free via `Cell::set` without borrowing `state`.
    #[inline(always)]
    pub(crate) fn replace_initialized_mutable(&self, value: Value) {
        debug_assert!(self.validates_initialized_mutable(&self.metadata().name));
        if let Some(encoded) = value.as_encoded_number()
            && self.0.cached_number.get().is_some()
        {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            self.0.cached_number.set(Some(encoded));
            std::mem::forget(value);
            crate::diagnostics::count!(initialized_mutable_writes);
            return;
        }
        let (next_state, next_cached) = state_and_cached(value);
        self.0.cached_number.set(next_cached);
        let mut state = self.0.state.borrow_mut();
        if matches!(&*state, BindingState::CachedNumber)
            || matches!(&*state, BindingState::Initialized(v) if v.is_primitive())
        {
            let old = std::mem::replace(&mut *state, next_state);
            std::mem::forget(old);
        } else {
            let old = std::mem::replace(&mut *state, next_state);
            drop(state);
            drop_owned_state(old);
        }
        crate::diagnostics::count!(initialized_mutable_writes);
    }

    /// Fast write for an already-initialized mutable `let` capture.
    /// Lock-free when both old and new values are numbers; declines without
    /// mutating state when in TDZ, `const`, or non-lexical so the caller falls
    /// back to the checked diagnostic error path.
    #[inline]
    pub(crate) fn try_replace_initialized_lexical(&self, value: Value) -> Result<(), Value> {
        let meta = self.metadata();
        if meta.kind != BindingKind::Lexical
            || meta.strict_write != WritePolicy::Mutable
            || meta.deletable
            || !meta.mutable
        {
            return Err(value);
        }
        if let Some(encoded) = value.as_encoded_number()
            && self.0.cached_number.get().is_some()
        {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            self.0.cached_number.set(Some(encoded));
            std::mem::forget(value);
            return Ok(());
        }
        let mut state = self.0.state.borrow_mut();
        match &*state {
            BindingState::CachedNumber => {
                let (next_state, next_cached) = state_and_cached(value);
                self.0.cached_number.set(next_cached);
                let old = std::mem::replace(&mut *state, next_state);
                std::mem::forget(old);
                Ok(())
            }
            BindingState::Initialized(v) if v.is_primitive() => {
                let (next_state, next_cached) = state_and_cached(value);
                self.0.cached_number.set(next_cached);
                let old = std::mem::replace(&mut *state, next_state);
                std::mem::forget(old);
                Ok(())
            }
            BindingState::Initialized(_) => {
                let (next_state, next_cached) = state_and_cached(value);
                self.0.cached_number.set(next_cached);
                let old = std::mem::replace(&mut *state, next_state);
                drop(state);
                drop_owned_state(old);
                Ok(())
            }
            _ => Err(value),
        }
    }

    pub(crate) fn fresh_uninitialized(&self) -> Self {
        Self::with_metadata(self.0.meta.clone(), None)
    }
    pub(crate) fn fresh_for_iteration(&self) -> Self {
        crate::diagnostics::count!(binding_cell_allocations);
        Self(Rc::new(CellStorage {
            meta: self.0.meta.clone(),
            cached_number: Cell::new(self.0.cached_number.get()),
            invalidated: Cell::new(self.0.invalidated.get()),
            realm_binding_tag: Cell::new(0),
            gc_slot: Cell::new(crate::value::heap_rc::GC_SLOT_UNVISITED),
            state: RefCell::new(self.0.state.borrow().clone()),
        }))
    }

    pub(crate) fn metadata(&self) -> &BindingMeta {
        &self.0.meta
    }

    /// Returns `true` when this cell is a non-deletable lexical `const`
    /// binding whose value can never change once initialized.
    #[inline(always)]
    pub(crate) fn is_permanently_immutable(&self) -> bool {
        let meta = self.metadata();
        !meta.mutable
            && !meta.deletable
            && meta.kind == BindingKind::Lexical
            && meta.strict_write == WritePolicy::Throw
    }

    #[inline(always)]
    pub(crate) fn is_initialized(&self) -> bool {
        self.0.cached_number.get().is_some()
            || matches!(
                *self.0.state.borrow(),
                BindingState::Initialized(_) | BindingState::LazyArguments(_)
            )
    }

    pub(crate) fn read(&self) -> Result<Value, RuntimeError> {
        if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            return Ok(Value::from_encoded_number(encoded));
        }
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => Ok(value.clone()),
            BindingState::CachedNumber => {
                debug_assert!(false, "cached_number invariant");
                Err(self.tdz_error())
            }
            BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => {
                Err(self.tdz_error())
            }
            BindingState::LazyArguments(_) => {
                drop(state);
                self.materialize_arguments();
                self.read()
            }
        }
    }

    pub(crate) fn initialize_arguments(
        &self,
        recipe: crate::function::ArgumentsRecipe,
    ) -> Result<(), RuntimeError> {
        let mut state = self.0.state.borrow_mut();
        if !matches!(*state, BindingState::Uninitialized) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: arguments binding already initialized".into(),
            });
        }
        *state = BindingState::LazyArguments(Rc::new(crate::function::LazyArguments::new(recipe)));
        Ok(())
    }

    /// A compiler-recorded parameter/body initialization copy. Lazy object
    /// identity is shared while the target binding remains independently mutable.
    pub(crate) fn copy_initialized_from(&self, source: &Self) -> Result<(), RuntimeError> {
        self.check_assignment(false)?;
        let source_cached = source.0.cached_number.get();
        let source_invalidated = source.0.invalidated.get();
        let source = source.0.state.borrow().clone();
        if matches!(source, BindingState::Uninitialized) {
            return Err(self.tdz_error());
        }
        self.0.cached_number.set(source_cached);
        self.0.invalidated.set(source_invalidated);
        *self.0.state.borrow_mut() = source;
        Ok(())
    }

    fn materialize_arguments(&self) {
        let recipe = {
            let mut state = self.0.state.borrow_mut();
            if !matches!(*state, BindingState::LazyArguments(_)) {
                return;
            }
            let BindingState::LazyArguments(recipe) =
                std::mem::replace(&mut *state, BindingState::Uninitialized)
            else {
                unreachable!("checked recipe")
            };
            recipe
        };
        // The factory reads only captured intrinsics/cells and installs own
        // descriptors. It performs no coercion, getter, trap, or JS callback.
        let value = recipe.value();
        let (next_state, next_cached) = state_and_cached(value);
        self.0.cached_number.set(next_cached);
        *self.0.state.borrow_mut() = next_state;
    }

    /// Fallible initialization that returns the original `value` untouched on
    /// failure (when the cell is not in `BindingState::Uninitialized`) so
    /// callers can restore source registers cleanly before slow-path fallback.
    #[inline]
    pub(crate) fn try_initialize(&self, value: Value) -> Result<(), Value> {
        let mut state = self.0.state.borrow_mut();
        if !matches!(*state, BindingState::Uninitialized) {
            return Err(value);
        }
        let (next_state, next_cached) = state_and_cached(value);
        self.0.cached_number.set(next_cached);
        *state = next_state;
        Ok(())
    }

    pub(crate) fn initialize(&self, value: Value) -> Result<(), RuntimeError> {
        let mut state = self.0.state.borrow_mut();
        if !matches!(*state, BindingState::Uninitialized) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: binding already initialized".to_owned(),
            });
        }
        let (next_state, next_cached) = state_and_cached(value);
        self.0.cached_number.set(next_cached);
        *state = next_state;
        Ok(())
    }

    pub(crate) fn check_assignment(&self, strict: bool) -> Result<(), RuntimeError> {
        if !self.is_initialized() {
            return Err(self.tdz_error());
        }
        if self.metadata().strict_write == WritePolicy::Throw
            || strict && self.metadata().strict_write == WritePolicy::IgnoreSloppy
        {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        Ok(())
    }

    /// SetMutableBinding: the dead-zone check, then the write policy, then
    /// the write, lock-free when both existing and new values are numbers.
    pub(crate) fn assign(&self, value: Value, strict: bool) -> Result<(), RuntimeError> {
        if let Some(encoded) = value.as_encoded_number()
            && self.0.cached_number.get().is_some()
        {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            std::mem::forget(value);
            return match self.metadata().strict_write {
                WritePolicy::Mutable | WritePolicy::InitializedMutable => {
                    self.0.cached_number.set(Some(encoded));
                    Ok(())
                }
                WritePolicy::IgnoreSloppy if !strict => Ok(()),
                WritePolicy::Throw | WritePolicy::IgnoreSloppy => Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: assignment to constant variable".to_owned(),
                }),
            };
        }
        let mut state = self.0.state.borrow_mut();
        if !matches!(
            *state,
            BindingState::CachedNumber
                | BindingState::Initialized(_)
                | BindingState::LazyArguments(_)
        ) {
            drop(state);
            return Err(self.tdz_error());
        }
        match self.metadata().strict_write {
            WritePolicy::Throw => {}
            WritePolicy::IgnoreSloppy if strict => {}
            WritePolicy::IgnoreSloppy => return Ok(()),
            WritePolicy::Mutable | WritePolicy::InitializedMutable => {
                let (next_state, next_cached) = state_and_cached(value);
                self.0.cached_number.set(next_cached);
                *state = next_state;
                return Ok(());
            }
        }
        drop(state);
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: assignment to constant variable".to_owned(),
        })
    }

    fn tdz_error(&self) -> RuntimeError {
        RuntimeError {
            thrown: None,
            message: format!(
                "ReferenceError: undefined identifier `{}`",
                self.0.meta.name
            ),
        }
    }

    /// A cache/diagnostic probe; semantic declarative reads use `read`.
    pub(crate) fn value_if_initialized(&self) -> Option<Value> {
        self.with_value(Clone::clone)
    }

    #[cold]
    #[inline(never)]
    fn copy_lazy_arguments_into(&self, dst: &mut Value) -> bool {
        self.materialize_arguments();
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => {
                let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
                drop(state);
                crate::bytecode::frame_bank::store_slot(dst, cloned);
                true
            }
            _ => false,
        }
    }

    /// Copies an initialized binding value directly into `dst` without
    /// returning an intermediate `Option<Value>` across `sret`, releasing the
    /// `RefCell` borrow before dropping any overwritten value in `dst`.
    #[inline(always)]
    pub(crate) fn copy_value_into(&self, dst: &mut Value) -> bool {
        let cloned = if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            Value::from_encoded_number(encoded)
        } else {
            let state = self.0.state.borrow();
            match &*state {
                BindingState::Initialized(value) => {
                    crate::bytecode::frame_bank::clone_value_fast(value)
                }
                BindingState::CachedNumber => {
                    debug_assert!(false, "cached_number invariant");
                    return false;
                }
                BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => return false,
                BindingState::LazyArguments(_) => {
                    drop(state);
                    return self.copy_lazy_arguments_into(dst);
                }
            }
        };
        crate::bytecode::frame_bank::store_slot(dst, cloned);
        true
    }

    #[inline(always)]
    pub(crate) fn borrow_state(&self) -> std::cell::Ref<'_, BindingState> {
        self.0.state.borrow()
    }

    #[cold]
    #[inline(never)]
    fn with_lazy_arguments_cold<R>(&self, read: impl FnOnce(&Value) -> R) -> Option<R> {
        self.materialize_arguments();
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => Some(read(value)),
            _ => None,
        }
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn with_value<R>(&self, read: impl FnOnce(&Value) -> R) -> Option<R> {
        if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            let value = Value::from_encoded_number(encoded);
            return Some(read(&value));
        }
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => Some(read(value)),
            BindingState::LazyArguments(_) => {
                drop(state);
                self.with_lazy_arguments_cold(read)
            }
            _ => None,
        }
    }

    pub(crate) fn new_object_storage_with_tag(name: String, value: Value, realm_tag: u16) -> Self {
        let mut meta = BindingMetaRef::dynamic(name, true, false);
        Rc::get_mut(&mut meta.owner).expect("fresh metadata").0[0].kind =
            BindingKind::ObjectStorage;
        let cell = Self::with_metadata(meta, Some(value));
        cell.0.realm_binding_tag.set(realm_tag);
        cell
    }

    pub(crate) fn new_realm_object_storage(name: String, value: Value, realm_tag: u16) -> Self {
        debug_assert_ne!(realm_tag, 0);
        Self::new_object_storage_with_tag(name, value, realm_tag)
    }

    #[inline(always)]
    pub(crate) fn realm_binding_tag(&self) -> u16 {
        self.0.realm_binding_tag.get()
    }

    /// Only global/host object-data caches may publish or invalidate values.
    /// Declaratives can change solely through Init/Assign.
    #[inline(always)]
    pub(crate) fn publish_object_value(&self, value: Value) -> bool {
        if self.metadata().kind != BindingKind::ObjectStorage {
            return false;
        }
        if let Some(n) = value.as_number() {
            self.publish_object_number_unchecked(n);
            return true;
        }
        self.0.cached_number.set(None);
        self.0.invalidated.set(false);
        let mut state = self.0.state.borrow_mut();
        if matches!(
            &*state,
            BindingState::CachedNumber
                | BindingState::Uninitialized
                | BindingState::InvalidatedObjectRoute
        ) || matches!(&*state, BindingState::Initialized(v) if v.is_primitive())
        {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            std::mem::forget(old);
        } else {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            drop(state);
            drop_owned_state(old);
        }
        true
    }

    #[cold]
    #[inline(never)]
    fn publish_object_number_cold(&self, number: f64) {
        self.0
            .cached_number
            .set(Some(EncodedNumber::from_f64(number)));
        self.0.invalidated.set(false);
        let mut state = self.0.state.borrow_mut();
        if matches!(
            &*state,
            BindingState::CachedNumber
                | BindingState::Uninitialized
                | BindingState::InvalidatedObjectRoute
        ) || matches!(&*state, BindingState::Initialized(v) if v.is_primitive())
        {
            let old = std::mem::replace(&mut *state, BindingState::CachedNumber);
            std::mem::forget(old);
        } else {
            let old = std::mem::replace(&mut *state, BindingState::CachedNumber);
            drop(state);
            drop_owned_state(old);
        }
    }

    /// Fast publish for sites that already proved `BindingKind::ObjectStorage`
    /// at IC population time. Lock-free when the cell already holds a number.
    #[inline(always)]
    pub(crate) fn publish_object_number_unchecked(&self, number: f64) {
        debug_assert_eq!(self.metadata().kind, BindingKind::ObjectStorage);
        if self.0.cached_number.get().is_some() {
            debug_assert!(!self.0.invalidated.get());
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            self.0
                .cached_number
                .set(Some(EncodedNumber::from_f64(number)));
            return;
        }
        self.publish_object_number_cold(number);
    }

    #[inline(always)]
    pub(crate) fn number_if_active_object_route(&self) -> Option<f64> {
        if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            Some(encoded.to_f64())
        } else {
            debug_assert!(!matches!(
                *self.0.state.borrow(),
                BindingState::CachedNumber
            ));
            None
        }
    }

    #[inline(always)]
    pub(crate) fn try_update_initialized_mutable_number(&self, delta: f64) -> bool {
        if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            let next = encoded.to_f64() + delta;
            self.0
                .cached_number
                .set(Some(EncodedNumber::from_f64(next)));
            crate::diagnostics::count!(initialized_mutable_writes);
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub(crate) fn try_update_lexical_number(&self, delta: f64) -> bool {
        let meta = self.metadata();
        if meta.kind != BindingKind::Lexical
            || !meta.mutable
            || meta.deletable
            || meta.strict_write != WritePolicy::Mutable
        {
            return false;
        }
        if let Some(encoded) = self.0.cached_number.get() {
            debug_assert!(matches!(*self.0.state.borrow(), BindingState::CachedNumber));
            let next = encoded.to_f64() + delta;
            self.0
                .cached_number
                .set(Some(EncodedNumber::from_f64(next)));
            true
        } else {
            false
        }
    }

    pub(crate) fn invalidate_object_route(&self) {
        if self.metadata().kind == BindingKind::ObjectStorage {
            self.0.cached_number.set(None);
            self.0.invalidated.set(true);
            self.0.realm_binding_tag.set(0);
            *self.0.state.borrow_mut() = BindingState::InvalidatedObjectRoute;
        }
    }

    #[inline(always)]
    pub(crate) fn object_route_is_invalidated(&self) -> bool {
        let inv = self.0.invalidated.get();
        debug_assert_eq!(
            inv,
            matches!(*self.0.state.borrow(), BindingState::InvalidatedObjectRoute)
        );
        inv
    }

    /// Performs callback-free mutations admitted by the initialized value.
    pub(crate) fn try_assign_in_place<R>(
        &self,
        strict: bool,
        admits: impl FnOnce(&Value) -> bool,
        mutate: impl FnOnce(&mut Value) -> R,
    ) -> Result<Option<R>, RuntimeError> {
        if let Some(encoded) = self.0.cached_number.get() {
            let mut val = Value::from_encoded_number(encoded);
            if !admits(&val) || self.metadata().strict_write == WritePolicy::IgnoreSloppy && !strict
            {
                return Ok(None);
            }
            self.check_assignment(strict)?;
            let out = mutate(&mut val);
            let (next_state, next_cached) = state_and_cached(val);
            self.0.cached_number.set(next_cached);
            if !matches!(next_state, BindingState::CachedNumber) {
                *self.0.state.borrow_mut() = next_state;
            }
            return Ok(Some(out));
        }
        let admitted = matches!(&*self.0.state.borrow(),
            BindingState::Initialized(value) if admits(value));
        if !admitted || self.metadata().strict_write == WritePolicy::IgnoreSloppy && !strict {
            return Ok(None);
        }
        self.check_assignment(strict)?;
        let mut state = self.0.state.borrow_mut();
        let BindingState::Initialized(value) = &mut *state else {
            unreachable!("callback-free mutation preserves initialized state")
        };
        let out = mutate(value);
        if let Some(n) = value.as_number() {
            self.0.cached_number.set(Some(EncodedNumber::from_f64(n)));
            *state = BindingState::CachedNumber;
        }
        Ok(Some(out))
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot.get()
    }

    #[inline(always)]
    pub(crate) fn set_gc_slot(&self, slot: u32) {
        self.0.gc_slot.set(slot);
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(state) = self.0.state.try_borrow() {
            match &*state {
                BindingState::Initialized(value) => visitor.visit_value(value),
                BindingState::LazyArguments(lazy) => visitor.visit_lazy_arguments(lazy),
                BindingState::Uninitialized
                | BindingState::InvalidatedObjectRoute
                | BindingState::CachedNumber => {}
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut state) = self.0.state.try_borrow_mut() {
            self.0.cached_number.set(None);
            self.0.invalidated.set(false);
            let old = std::mem::replace(&mut *state, BindingState::Uninitialized);
            if let BindingState::Initialized(mut value) = old {
                crate::value::teardown::defer_if_last(&mut value, pending);
            }
        }
    }
}

impl std::fmt::Debug for BindingCell {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BindingCell")
            .field("meta", &self.0.meta)
            .field("state", &self.0.state.borrow())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_then_get_roundtrips() {
        let cell = BindingCell::new(Value::number(1.0));
        assert!(matches!(cell.read().unwrap().view(), crate::ValueView::Number(n) if n == 1.0));
    }

    #[test]
    fn undefined_starts_undefined() {
        assert!((BindingCell::undefined().read().unwrap()).is_undefined());
    }

    #[test]
    fn set_is_visible_through_a_shared_clone() {
        let declaring = BindingCell::new(Value::number(0.0));
        // A closure capturing the same binding clones the cell.
        let captured = declaring.clone();
        captured.assign(Value::number(42.0), false).unwrap();
        // The declaring frame observes the closure's write — the whole point of
        // a shared cell vs. the old snapshot model.
        assert!(
            matches!(declaring.read().unwrap().view(), crate::ValueView::Number(n) if n == 42.0)
        );
    }

    #[test]
    fn with_value_reads_without_changing_the_cell() {
        let cell = BindingCell::new(Value::number(42.0));
        let number = cell.with_value(|value| match value.view() {
            crate::ValueView::Number(number) => Some(number),
            _ => None,
        });
        assert_eq!(number, Some(Some(42.0)));
        assert!(
            matches!(cell.read().unwrap().view(), crate::ValueView::Number(number) if number == 42.0)
        );
    }

    #[test]
    fn ptr_eq_tracks_cell_identity_not_value() {
        let cell = BindingCell::new(Value::number(1.0));
        let same = cell.clone();
        let distinct = BindingCell::new(Value::number(1.0));
        assert!(cell.ptr_eq(&same));
        assert!(!cell.ptr_eq(&distinct));
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    #[test]
    fn tdz_assign_cannot_initialize_and_init_keeps_shared_identity() {
        let cell =
            BindingCell::with_metadata(BindingMetaRef::dynamic("value".into(), true, false), None);
        let captured = cell.clone();
        assert!(
            captured
                .read()
                .unwrap_err()
                .message
                .starts_with("ReferenceError")
        );
        assert!(
            captured
                .assign(Value::number(2.0), false)
                .unwrap_err()
                .message
                .starts_with("ReferenceError")
        );
        assert!(!cell.is_initialized());
        cell.initialize(Value::number(3.0)).unwrap();
        assert_eq!(captured.read(), Ok(Value::number(3.0)));
        assert!(cell.ptr_eq(&captured));
        assert!(cell.initialize(Value::number(4.0)).is_err());
        assert_eq!(captured.read(), Ok(Value::number(3.0)));
    }

    #[test]
    fn const_assign_rejects_same_value_without_changing_the_cell() {
        let cell = BindingCell::with_metadata(
            BindingMetaRef::dynamic("constant".into(), false, false),
            None,
        );
        cell.initialize(Value::number(3.0)).unwrap();
        for strict in [false, true] {
            assert!(
                cell.assign(Value::number(3.0), strict)
                    .unwrap_err()
                    .message
                    .starts_with("TypeError")
            );
            assert_eq!(cell.read(), Ok(Value::number(3.0)));
        }
    }
}

#[cfg(test)]
mod arguments_tests {
    use super::*;
    use crate::Function;

    fn arguments_cell(function: &Function) -> &BindingCell {
        function
            .upvalues
            .iter()
            .find(|cell| cell.metadata().kind == BindingKind::Arguments)
            .expect("closure retains its declaring arguments binding")
    }

    #[test]
    fn escaping_arguments_materialize_one_identity_on_first_read() {
        let crate::ValueOwned::Function(read) =
            (crate::eval("function make(value) { return () => arguments; } make(8);").unwrap())
                .into_owned()
        else {
            panic!("arguments reader");
        };
        let cell = arguments_cell(&read);
        assert!(cell.is_initialized());
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        let _ = format!("{cell:?}");
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        let first = cell.read().unwrap();
        assert!(matches!(first.view(), crate::ValueView::Object(_)));
        assert_eq!(cell.read(), Ok(first));
    }

    #[test]
    fn overwriting_an_unread_arguments_binding_discards_its_recipe() {
        let crate::ValueOwned::Function(read) =
            (crate::eval("function make(value) { return () => arguments; } make(8);").unwrap())
                .into_owned()
        else {
            panic!("arguments reader");
        };
        let cell = arguments_cell(&read);
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        cell.assign(Value::number(7.0), false).unwrap();
        assert_eq!(cell.read(), Ok(Value::number(7.0)));
    }

    #[test]
    fn suspended_arguments_keep_mapped_cells_before_first_read() {
        let crate::ValueOwned::Array(values) = (crate::eval(
            "function* g(value) { yield () => arguments; value = 9; } const it = g(2); [it.next().value, it];"
        ).unwrap()).into_owned() else { panic!("generator and reader"); };
        let values = values.to_vec();
        let Some(read) = (values[0]).as_function() else {
            panic!("reader");
        };
        let cell = arguments_cell(read);
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        let mut root_root = crate::context::HostRoot::new(read.creation_realm().clone());
        let mut root = root_root.context();
        let next = crate::property_value(values[1].clone(), "next", &mut root).unwrap();
        crate::call_function(next, values[1].clone(), Vec::new(), &mut root, false).unwrap();
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        let args = cell.read().unwrap();
        assert_eq!(
            crate::property_value(args, "0", &mut root),
            Ok(Value::number(9.0))
        );
    }

    #[cfg(feature = "perf-counters")]
    #[test]
    fn bytecode_and_eval_overwrites_create_no_arguments_object() {
        for source in [
            "function f(value) { if (value < 0) return arguments; arguments = 5; return value; } f(2);",
            "function f(value) { eval('arguments = 5'); return value; } f(2);",
            "function f(value = 0) { var arguments; if (value < 0) return arguments; arguments = 5; return value; } f(2);",
            "function f(read = () => arguments) { var arguments; arguments = 5; return 2; } f();",
        ] {
            crate::reset_counters();
            assert_eq!(crate::eval(source), Ok(Value::number(2.0)));
            let counters = crate::counters().unwrap();
            assert_eq!(counters.arguments_recipes, 1, "{source}");
            assert_eq!(counters.arguments_materializations, 0, "{source}");
        }
    }

    #[cfg(feature = "perf-counters")]
    #[test]
    fn copied_parameter_and_body_values_run_the_factory_once() {
        crate::reset_counters();
        assert_eq!(
            crate::eval(
                "function f(read = () => arguments) { var arguments; const own = arguments; return read() === own; } f();"
            ),
            Ok(Value::boolean(true))
        );
        let counters = crate::counters().unwrap();
        assert_eq!(counters.arguments_recipes, 1);
        assert_eq!(counters.arguments_materializations, 1);
        crate::reset_counters();
        assert_eq!(
            crate::eval("function f(value) { return item => value + item; } f(2)(3);"),
            Ok(Value::number(5.0))
        );
        let counters = crate::counters().unwrap();
        assert_eq!(counters.arguments_recipes, 0);
        assert_eq!(counters.arguments_materializations, 0);
    }
}

#[cfg(test)]
mod object_route_tests {
    use super::*;

    #[test]
    fn invalidation_drops_only_object_routes_without_manufacturing_tdz_values() {
        let cache = BindingCell::new_object_storage_with_tag("name".into(), Value::number(1.0), 0);
        cache.invalidate_object_route();
        assert!(cache.object_route_is_invalidated());
        assert!(cache.value_if_initialized().is_none());
        assert!(cache.publish_object_value(Value::number(2.0)));
        assert_eq!(cache.read(), Ok(Value::number(2.0)));
        let lexical =
            BindingCell::with_metadata(BindingMetaRef::dynamic("name".into(), false, false), None);
        lexical.invalidate_object_route();
        assert!(!lexical.object_route_is_invalidated());
        assert!(!lexical.publish_object_value(Value::number(9.0)));
        assert!(!lexical.is_initialized());
        lexical.initialize(Value::number(3.0)).unwrap();
        assert!(lexical.assign(Value::number(4.0), false).is_err());
        assert_eq!(lexical.read(), Ok(Value::number(3.0)));
    }
}

#[inline(never)]
fn drop_owned_state(state: BindingState) {
    match state {
        BindingState::Initialized(value) => match value.into_owned() {
            crate::ValueOwned::Undefined
            | crate::ValueOwned::Null
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::Boolean(_) => {}
            crate::ValueOwned::BigInt(v) => drop(v),
            crate::ValueOwned::String(v) => drop(v),
            crate::ValueOwned::Function(v) => drop(v),
            crate::ValueOwned::Array(v) => drop(v),
            crate::ValueOwned::Object(v) => drop(v),
            crate::ValueOwned::Proxy(v) => drop(v),
            crate::ValueOwned::Map(v) => drop(v),
            crate::ValueOwned::Set(v) => drop(v),
        },
        BindingState::LazyArguments(v) => drop(v),
        BindingState::Uninitialized
        | BindingState::InvalidatedObjectRoute
        | BindingState::CachedNumber => {}
    }
}
