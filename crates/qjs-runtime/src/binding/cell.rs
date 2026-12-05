//! A shared declarative location and its immutable declaration metadata.
//!
//! State and value have one owner; every captured route retains this same Rc.
//! Initialization and assignment are distinct operations, and failed writes
//! leave the state unchanged. No storage borrow may survive a JS callback.

use super::{
    BindingId, BindingKind, BindingMeta, BindingMetaRef, BindingMetadata, InitPolicy, LocalSlot,
    WritePolicy,
};
use crate::{RuntimeError, Value};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug)]
pub(crate) enum BindingState {
    Uninitialized,
    InvalidatedObjectRoute,
    Initialized(Value),
    LazyArguments(Rc<crate::function::LazyArguments>),
}

struct CellStorage {
    meta: BindingMetaRef,
    state: RefCell<BindingState>,
}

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
        Self::new(Value::Undefined)
    }

    pub(crate) fn with_metadata(meta: BindingMetaRef, value: Option<Value>) -> Self {
        crate::diagnostics::count!(binding_cell_allocations);
        let state = value.map_or(BindingState::Uninitialized, BindingState::Initialized);
        Self(Rc::new(CellStorage {
            meta,
            state: RefCell::new(state),
        }))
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
            && matches!(*self.0.state.borrow(), BindingState::Initialized(_))
    }

    /// Only a statically selected, link-validated capture may call this operation.
    /// A single safe borrow publishes the replacement; no policy/TDZ lookup runs
    /// in release. Scalar ownership is tested solely to avoid generic drop glue.
    #[inline(always)]
    pub(crate) fn replace_initialized_mutable(&self, value: Value) {
        debug_assert!(self.validates_initialized_mutable(&self.metadata().name));
        let mut state = self.0.state.borrow_mut();
        if matches!(
            &*state,
            BindingState::Initialized(
                Value::Number(_) | Value::Boolean(_) | Value::Null | Value::Undefined
            )
        ) {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            std::mem::forget(old);
        } else {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            drop(state);
            drop_owned_state(old);
        }
        crate::diagnostics::count!(initialized_mutable_writes);
    }

    /// Fast single-borrow write for an already-initialized mutable `let` capture.
    /// Declines without mutating state when in TDZ, `const`, or non-lexical so
    /// the caller falls back to the checked diagnostic error path.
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
        let mut state = self.0.state.borrow_mut();
        match &*state {
            BindingState::Initialized(
                Value::Number(_) | Value::Boolean(_) | Value::Null | Value::Undefined,
            ) => {
                let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
                std::mem::forget(old);
                Ok(())
            }
            BindingState::Initialized(_) => {
                let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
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
            state: RefCell::new(self.0.state.borrow().clone()),
        }))
    }

    pub(crate) fn metadata(&self) -> &BindingMeta {
        &self.0.meta
    }

    pub(crate) fn is_initialized(&self) -> bool {
        matches!(
            *self.0.state.borrow(),
            BindingState::Initialized(_) | BindingState::LazyArguments(_)
        )
    }

    pub(crate) fn read(&self) -> Result<Value, RuntimeError> {
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => Ok(value.clone()),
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
        let source = source.0.state.borrow().clone();
        if matches!(source, BindingState::Uninitialized) {
            return Err(self.tdz_error());
        }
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
        *self.0.state.borrow_mut() = BindingState::Initialized(value);
    }

    pub(crate) fn initialize(&self, value: Value) -> Result<(), RuntimeError> {
        let mut state = self.0.state.borrow_mut();
        if !matches!(*state, BindingState::Uninitialized) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: binding already initialized".to_owned(),
            });
        }
        *state = BindingState::Initialized(value);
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
    /// the write, under one state borrow and one metadata lookup.
    pub(crate) fn assign(&self, value: Value, strict: bool) -> Result<(), RuntimeError> {
        let mut state = self.0.state.borrow_mut();
        if !matches!(
            *state,
            BindingState::Initialized(_) | BindingState::LazyArguments(_)
        ) {
            drop(state);
            return Err(self.tdz_error());
        }
        match self.metadata().strict_write {
            WritePolicy::Throw => {}
            WritePolicy::IgnoreSloppy if strict => {}
            WritePolicy::IgnoreSloppy => return Ok(()),
            WritePolicy::Mutable | WritePolicy::InitializedMutable => {
                *state = BindingState::Initialized(value);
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

    /// Copies an initialized binding value directly into `dst` without
    /// returning an intermediate `Option<Value>` across `sret`, releasing the
    /// `RefCell` borrow before dropping any overwritten value in `dst`.
    #[inline(always)]
    pub(crate) fn copy_value_into(&self, dst: &mut Value) -> bool {
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => {
                match value {
                    Value::Number(number) => {
                        let number = *number;
                        drop(state);
                        crate::bytecode::frame_bank::store_number_slot(dst, number);
                    }
                    Value::Boolean(boolean) => {
                        let boolean = *boolean;
                        drop(state);
                        crate::bytecode::frame_bank::store_bool_slot(dst, boolean);
                    }
                    Value::Null => {
                        drop(state);
                        crate::bytecode::frame_bank::store_slot(dst, Value::Null);
                    }
                    Value::Undefined => {
                        drop(state);
                        crate::bytecode::frame_bank::clear_slot(dst);
                    }
                    heap => {
                        let cloned = crate::bytecode::frame_bank::clone_heap_value_cold(heap);
                        drop(state);
                        crate::bytecode::frame_bank::store_slot(dst, cloned);
                    }
                }
                true
            }
            BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => false,
            BindingState::LazyArguments(_) => {
                drop(state);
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
        }
    }

    #[inline(always)]
    pub(crate) fn with_value<R>(&self, read: impl FnOnce(&Value) -> R) -> Option<R> {
        let state = self.0.state.borrow();
        match &*state {
            BindingState::Initialized(value) => Some(read(value)),
            BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => None,
            BindingState::LazyArguments(_) => {
                drop(state);
                self.materialize_arguments();
                let state = self.0.state.borrow();
                match &*state {
                    BindingState::Initialized(value) => Some(read(value)),
                    _ => None,
                }
            }
        }
    }

    pub(crate) fn new_object_storage(name: String, value: Value) -> Self {
        let mut meta = BindingMetaRef::dynamic(name, true, false);
        Rc::get_mut(&mut meta.owner).expect("fresh metadata").0[0].kind =
            BindingKind::ObjectStorage;
        Self::with_metadata(meta, Some(value))
    }

    /// Only global/host object-data caches may publish or invalidate values.
    /// Declaratives can change solely through Init/Assign.
    #[inline(always)]
    pub(crate) fn publish_object_value(&self, value: Value) -> bool {
        if self.metadata().kind != BindingKind::ObjectStorage {
            return false;
        }
        let mut state = self.0.state.borrow_mut();
        if matches!(
            &*state,
            BindingState::Initialized(
                Value::Number(_) | Value::Boolean(_) | Value::Null | Value::Undefined
            )
        ) {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            std::mem::forget(old);
        } else {
            let old = std::mem::replace(&mut *state, BindingState::Initialized(value));
            drop(state);
            drop_owned_state(old);
        }
        true
    }

    #[inline(always)]
    pub(crate) fn publish_object_number(&self, number: f64) -> bool {
        if self.metadata().kind != BindingKind::ObjectStorage {
            return false;
        }
        let mut state = self.0.state.borrow_mut();
        if let BindingState::Initialized(Value::Number(slot)) = &mut *state {
            *slot = number;
            return true;
        }
        drop(state);
        self.publish_object_value(Value::Number(number))
    }

    /// Writes a numeric `ObjectStorage` binding in place under one `RefCell`
    /// borrow when already initialized as `Value::Number`. `write_object` must
    /// be callback-free and drop-free (e.g. in-place `f64` overwrite on
    /// `globalThis`), leaving `self` unchanged if it returns `false`.
    #[inline(always)]
    pub(crate) fn try_write_active_object_number(
        &self,
        number: f64,
        write_object: impl FnOnce(f64) -> bool,
    ) -> bool {
        if self.metadata().kind != BindingKind::ObjectStorage {
            return false;
        }
        let mut state = self.0.state.borrow_mut();
        if let BindingState::Initialized(Value::Number(slot)) = &mut *state
            && write_object(number)
        {
            *slot = number;
            return true;
        }
        false
    }

    /// Updates a numeric `ObjectStorage` binding by `delta` in place under one
    /// `RefCell` borrow. `write_object` must be callback-free and drop-free,
    /// leaving `self` unchanged if it returns `false`.
    #[inline(always)]
    pub(crate) fn try_update_active_object_number(
        &self,
        delta: f64,
        write_object: impl FnOnce(f64) -> bool,
    ) -> bool {
        if self.metadata().kind != BindingKind::ObjectStorage {
            return false;
        }
        let mut state = self.0.state.borrow_mut();
        if let BindingState::Initialized(Value::Number(slot)) = &mut *state {
            let next = *slot + delta;
            if write_object(next) {
                *slot = next;
                return true;
            }
        }
        false
    }

    #[inline(always)]
    pub(crate) fn number_if_active_object_route(&self) -> Option<f64> {
        match &*self.0.state.borrow() {
            BindingState::Initialized(Value::Number(n)) => Some(*n),
            _ => None,
        }
    }

    #[inline(always)]
    pub(crate) fn try_update_initialized_mutable_number(&self, delta: f64) -> bool {
        let mut state = self.0.state.borrow_mut();
        if let BindingState::Initialized(Value::Number(n)) = &mut *state {
            *n += delta;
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
        let mut state = self.0.state.borrow_mut();
        if let BindingState::Initialized(Value::Number(n)) = &mut *state {
            *n += delta;
            true
        } else {
            false
        }
    }

    pub(crate) fn invalidate_object_route(&self) {
        if self.metadata().kind == BindingKind::ObjectStorage {
            *self.0.state.borrow_mut() = BindingState::InvalidatedObjectRoute;
        }
    }

    #[inline(always)]
    pub(crate) fn object_route_is_invalidated(&self) -> bool {
        matches!(*self.0.state.borrow(), BindingState::InvalidatedObjectRoute)
    }

    /// Performs callback-free mutations admitted by the initialized value.
    pub(crate) fn try_assign_in_place<R>(
        &self,
        strict: bool,
        admits: impl FnOnce(&Value) -> bool,
        mutate: impl FnOnce(&mut Value) -> R,
    ) -> Result<Option<R>, RuntimeError> {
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
        Ok(Some(mutate(value)))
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

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(state) = self.0.state.try_borrow() {
            match &*state {
                BindingState::Initialized(value) => visitor.visit_value(value),
                BindingState::LazyArguments(lazy) => visitor.visit_lazy_arguments(lazy),
                BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => {}
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut state) = self.0.state.try_borrow_mut() {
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
        let cell = BindingCell::new(Value::Number(1.0));
        assert!(matches!(cell.read().unwrap(), Value::Number(n) if n == 1.0));
    }

    #[test]
    fn undefined_starts_undefined() {
        assert!(matches!(
            BindingCell::undefined().read().unwrap(),
            Value::Undefined
        ));
    }

    #[test]
    fn set_is_visible_through_a_shared_clone() {
        let declaring = BindingCell::new(Value::Number(0.0));
        // A closure capturing the same binding clones the cell.
        let captured = declaring.clone();
        captured.assign(Value::Number(42.0), false).unwrap();
        // The declaring frame observes the closure's write — the whole point of
        // a shared cell vs. the old snapshot model.
        assert!(matches!(declaring.read().unwrap(), Value::Number(n) if n == 42.0));
    }

    #[test]
    fn with_value_reads_without_changing_the_cell() {
        let cell = BindingCell::new(Value::Number(42.0));
        let number = cell.with_value(|value| match value {
            Value::Number(number) => Some(*number),
            _ => None,
        });
        assert_eq!(number, Some(Some(42.0)));
        assert!(matches!(cell.read().unwrap(), Value::Number(number) if number == 42.0));
    }

    #[test]
    fn ptr_eq_tracks_cell_identity_not_value() {
        let cell = BindingCell::new(Value::Number(1.0));
        let same = cell.clone();
        let distinct = BindingCell::new(Value::Number(1.0));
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
                .assign(Value::Number(2.0), false)
                .unwrap_err()
                .message
                .starts_with("ReferenceError")
        );
        assert!(!cell.is_initialized());
        cell.initialize(Value::Number(3.0)).unwrap();
        assert_eq!(captured.read(), Ok(Value::Number(3.0)));
        assert!(cell.ptr_eq(&captured));
        assert!(cell.initialize(Value::Number(4.0)).is_err());
        assert_eq!(captured.read(), Ok(Value::Number(3.0)));
    }

    #[test]
    fn const_assign_rejects_same_value_without_changing_the_cell() {
        let cell = BindingCell::with_metadata(
            BindingMetaRef::dynamic("constant".into(), false, false),
            None,
        );
        cell.initialize(Value::Number(3.0)).unwrap();
        for strict in [false, true] {
            assert!(
                cell.assign(Value::Number(3.0), strict)
                    .unwrap_err()
                    .message
                    .starts_with("TypeError")
            );
            assert_eq!(cell.read(), Ok(Value::Number(3.0)));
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
        let Value::Function(read) =
            crate::eval("function make(value) { return () => arguments; } make(8);").unwrap()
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
        assert!(matches!(first, Value::Object(_)));
        assert_eq!(cell.read(), Ok(first));
    }

    #[test]
    fn overwriting_an_unread_arguments_binding_discards_its_recipe() {
        let Value::Function(read) =
            crate::eval("function make(value) { return () => arguments; } make(8);").unwrap()
        else {
            panic!("arguments reader");
        };
        let cell = arguments_cell(&read);
        assert!(matches!(
            *cell.0.state.borrow(),
            BindingState::LazyArguments(_)
        ));
        cell.assign(Value::Number(7.0), false).unwrap();
        assert_eq!(cell.read(), Ok(Value::Number(7.0)));
    }

    #[test]
    fn suspended_arguments_keep_mapped_cells_before_first_read() {
        let Value::Array(values) = crate::eval(
            "function* g(value) { yield () => arguments; value = 9; } const it = g(2); [it.next().value, it];"
        ).unwrap() else { panic!("generator and reader"); };
        let values = values.to_vec();
        let Value::Function(read) = &values[0] else {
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
            Ok(Value::Number(9.0))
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
            assert_eq!(crate::eval(source), Ok(Value::Number(2.0)));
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
            Ok(Value::Boolean(true))
        );
        let counters = crate::counters().unwrap();
        assert_eq!(counters.arguments_recipes, 1);
        assert_eq!(counters.arguments_materializations, 1);
        crate::reset_counters();
        assert_eq!(
            crate::eval("function f(value) { return item => value + item; } f(2)(3);"),
            Ok(Value::Number(5.0))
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
        let cache = BindingCell::new_object_storage("name".into(), Value::Number(1.0));
        cache.invalidate_object_route();
        assert!(cache.object_route_is_invalidated());
        assert!(cache.value_if_initialized().is_none());
        assert!(cache.publish_object_value(Value::Number(2.0)));
        assert_eq!(cache.read(), Ok(Value::Number(2.0)));
        let lexical =
            BindingCell::with_metadata(BindingMetaRef::dynamic("name".into(), false, false), None);
        lexical.invalidate_object_route();
        assert!(!lexical.object_route_is_invalidated());
        assert!(!lexical.publish_object_value(Value::Number(9.0)));
        assert!(!lexical.is_initialized());
        lexical.initialize(Value::Number(3.0)).unwrap();
        assert!(lexical.assign(Value::Number(4.0), false).is_err());
        assert_eq!(lexical.read(), Ok(Value::Number(3.0)));
    }
}

#[inline(never)]
fn drop_owned_state(state: BindingState) {
    match state {
        BindingState::Initialized(value) => match value {
            Value::Undefined | Value::Null | Value::Number(_) | Value::Boolean(_) => {}
            Value::BigInt(v) => drop(v),
            Value::String(v) => drop(v),
            Value::Function(v) => drop(v),
            Value::Array(v) => drop(v),
            Value::Object(v) => drop(v),
            Value::Proxy(v) => drop(v),
            Value::Map(v) => drop(v),
            Value::Set(v) => drop(v),
        },
        BindingState::LazyArguments(v) => drop(v),
        BindingState::Uninitialized | BindingState::InvalidatedObjectRoute => {}
    }
}
