//! Typed ECMAScript internal slots for built-in objects and iterators.
//!
//! Storing internal slots here rather than in `NamedStore` keeps every JS
//! string key (including NUL-prefixed keys) unreserved and prevents plain JS
//! property access from forging brands or mutating internal state. Borrowed
//! slot storage never survives an observable JS call.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use crate::{
    JsString, MapRef, SetRef,
    value::{WeakTarget, teardown},
};

use super::{ObjectRef, Value, cold::ColdPayload};

#[derive(Clone)]
pub(crate) struct SymbolSlots {
    pub(crate) description: Option<JsString>,
    pub(crate) wrapped: Option<ObjectRef>,
}

#[derive(Clone)]
pub(crate) struct RegExpSlots {
    pub(crate) source: JsString,
    pub(crate) flags: JsString,
}

#[derive(Clone)]
pub(crate) struct DataViewSlots {
    pub(crate) buffer: ObjectRef,
    pub(crate) byte_length: usize,
    pub(crate) byte_length_tracking: bool,
    pub(crate) byte_offset: usize,
}

pub(crate) struct FinalizationRegistryCell {
    pub(crate) target: Option<WeakTarget>,
    pub(crate) holdings: Value,
    pub(crate) unregister_token: Option<WeakTarget>,
}

pub(crate) struct FinalizationRegistrySlots {
    pub(crate) cleanup_callback: Value,
    pub(crate) cells: Vec<FinalizationRegistryCell>,
    pub(crate) cleanup_queued: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum DisposableResourceKind {
    Use,
    Adopt,
    Defer,
}

pub(crate) struct DisposableResource {
    pub(crate) kind: DisposableResourceKind,
    pub(crate) value: Value,
    pub(crate) method: Value,
}

pub(crate) struct DisposableStackSlots {
    pub(crate) is_async: bool,
    pub(crate) disposed: bool,
    pub(crate) resources: Vec<DisposableResource>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromiseState {
    Pending,
    Fulfilled,
    Rejected,
}

impl PromiseState {
    #[cfg(test)]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Fulfilled => "fulfilled",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Clone)]
pub(crate) enum PromiseReactionTarget {
    NativePromise(ObjectRef),
    Functions { resolve: Value, reject: Value },
}

#[derive(Clone)]
pub(crate) struct PromiseReaction {
    pub(crate) handler: Value,
    pub(crate) target: PromiseReactionTarget,
    pub(crate) fulfill: bool,
}

pub(crate) struct PromiseSlots {
    pub(crate) state: PromiseState,
    pub(crate) result: Value,
    pub(crate) reactions: Vec<PromiseReaction>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayIteratorKind {
    Key,
    Value,
    KeyValue,
}

#[derive(Clone)]
pub(crate) struct ArrayIteratorSlots {
    pub(crate) target: Value,
    pub(crate) next_index: usize,
    pub(crate) done: bool,
    pub(crate) kind: ArrayIteratorKind,
}

#[derive(Clone)]
pub(crate) struct StringIteratorSlots {
    pub(crate) string: JsString,
    pub(crate) next_index: usize,
    pub(crate) done: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MapIteratorKind {
    Key,
    Value,
    KeyValue,
}

#[derive(Clone)]
pub(crate) struct MapIteratorSlots {
    pub(crate) map: MapRef,
    pub(crate) next_index: usize,
    pub(crate) done: bool,
    pub(crate) kind: MapIteratorKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetIteratorKind {
    Value,
    KeyValue,
}

#[derive(Clone)]
pub(crate) struct SetIteratorSlots {
    pub(crate) set: SetRef,
    pub(crate) next_index: usize,
    pub(crate) done: bool,
    pub(crate) kind: SetIteratorKind,
}

#[derive(Clone)]
pub(crate) struct RegExpStringIteratorSlots {
    pub(crate) regexp: Value,
    pub(crate) string: JsString,
    pub(crate) global: bool,
    pub(crate) unicode: bool,
    pub(crate) done: bool,
}

#[derive(Clone)]
pub(crate) struct WrapForValidIteratorSlots {
    pub(crate) iterator: Value,
    pub(crate) next: Value,
}

pub(crate) enum IteratorHelperState {
    Map {
        underlying: Value,
        next: Value,
        callback: Value,
        counter: usize,
    },
    Filter {
        underlying: Value,
        next: Value,
        callback: Value,
        counter: usize,
    },
    Take {
        underlying: Value,
        next: Value,
        remaining: f64,
    },
    Drop {
        underlying: Value,
        next: Value,
        remaining: f64,
    },
    FlatMap {
        underlying: Value,
        next: Value,
        callback: Value,
        counter: usize,
        inner: Option<(Value, Value)>,
    },
    Concat {
        items: Vec<(Value, Value)>,
        index: usize,
        active: Option<(Value, Value)>,
    },
    Zip(crate::iterator::ZipState),
}

pub(crate) struct IteratorHelperSlots {
    pub(crate) done: Cell<bool>,
    pub(crate) executing: Cell<bool>,
    pub(crate) started: Cell<bool>,
    pub(crate) state: RefCell<IteratorHelperState>,
}

impl IteratorHelperSlots {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        let Ok(state) = self.state.try_borrow() else {
            return;
        };
        match &*state {
            IteratorHelperState::Map {
                underlying,
                next,
                callback,
                ..
            }
            | IteratorHelperState::Filter {
                underlying,
                next,
                callback,
                ..
            } => {
                visitor.visit_value(underlying);
                visitor.visit_value(next);
                visitor.visit_value(callback);
            }
            IteratorHelperState::Take {
                underlying, next, ..
            }
            | IteratorHelperState::Drop {
                underlying, next, ..
            } => {
                visitor.visit_value(underlying);
                visitor.visit_value(next);
            }
            IteratorHelperState::FlatMap {
                underlying,
                next,
                callback,
                inner,
                ..
            } => {
                visitor.visit_value(underlying);
                visitor.visit_value(next);
                visitor.visit_value(callback);
                if let Some((inner_iter, inner_next)) = inner {
                    visitor.visit_value(inner_iter);
                    visitor.visit_value(inner_next);
                }
            }
            IteratorHelperState::Concat { items, active, .. } => {
                for (item, method) in items {
                    visitor.visit_value(item);
                    visitor.visit_value(method);
                }
                if let Some((iter, next)) = active {
                    visitor.visit_value(iter);
                    visitor.visit_value(next);
                }
            }
            IteratorHelperState::Zip(zip) => zip.visit_gc_edges(visitor),
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        Self::defer_state_children(&mut state, pending);
        *state = IteratorHelperState::Concat {
            items: Vec::new(),
            index: 0,
            active: None,
        };
        self.done.set(true);
    }

    fn defer_state_children(state: &mut IteratorHelperState, pending: &mut Vec<Value>) {
        match state {
            IteratorHelperState::Map {
                underlying,
                next,
                callback,
                ..
            }
            | IteratorHelperState::Filter {
                underlying,
                next,
                callback,
                ..
            } => {
                teardown::defer_if_last(underlying, pending);
                teardown::defer_if_last(next, pending);
                teardown::defer_if_last(callback, pending);
            }
            IteratorHelperState::Take {
                underlying, next, ..
            }
            | IteratorHelperState::Drop {
                underlying, next, ..
            } => {
                teardown::defer_if_last(underlying, pending);
                teardown::defer_if_last(next, pending);
            }
            IteratorHelperState::FlatMap {
                underlying,
                next,
                callback,
                inner,
                ..
            } => {
                teardown::defer_if_last(underlying, pending);
                teardown::defer_if_last(next, pending);
                teardown::defer_if_last(callback, pending);
                if let Some((inner_iter, inner_next)) = inner {
                    teardown::defer_if_last(inner_iter, pending);
                    teardown::defer_if_last(inner_next, pending);
                }
            }
            IteratorHelperState::Concat { items, active, .. } => {
                for (item, method) in items {
                    teardown::defer_if_last(item, pending);
                    teardown::defer_if_last(method, pending);
                }
                if let Some((iter, next)) = active {
                    teardown::defer_if_last(iter, pending);
                    teardown::defer_if_last(next, pending);
                }
            }
            IteratorHelperState::Zip(zip) => zip.defer_children(pending),
        }
    }
}

pub(super) enum BuiltinSlot {
    Boolean(bool),
    Number(f64),
    BigInt(crate::value::BigIntRef),
    Symbol(SymbolSlots),
    RegExp(RegExpSlots),
    DataView(DataViewSlots),
    WeakMap(crate::weak_map::WeakMapSlots),
    WeakSet(crate::weak_set::WeakSetSlots),
    WeakRef(WeakTarget),
    FinalizationRegistry(FinalizationRegistrySlots),
    DisposableStack(DisposableStackSlots),
    Promise(PromiseSlots),
    ArrayIterator(ArrayIteratorSlots),
    StringIterator(StringIteratorSlots),
    MapIterator(MapIteratorSlots),
    SetIterator(SetIteratorSlots),
    RegExpStringIterator(RegExpStringIteratorSlots),
    WrapForValidIterator(WrapForValidIteratorSlots),
    IteratorHelper(Rc<IteratorHelperSlots>),
}

impl BuiltinSlot {
    pub(super) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        match std::mem::replace(self, Self::Boolean(false)) {
            Self::Boolean(_)
            | Self::Number(_)
            | Self::BigInt(_)
            | Self::RegExp(_)
            | Self::StringIterator(_)
            | Self::WeakRef(_) => {}
            Self::WeakSet(mut slots) => {
                slots.clear();
            }
            Self::WeakMap(mut slots) => {
                slots.defer_children(pending);
            }
            Self::MapIterator(slots) => {
                teardown::defer_map_if_last(slots.map, pending);
            }
            Self::SetIterator(slots) => {
                teardown::defer_set_if_last(slots.set, pending);
            }
            Self::Symbol(slots) => {
                if let Some(wrapped) = slots.wrapped {
                    teardown::defer_object_if_last(wrapped, pending);
                }
            }
            Self::DataView(slots) => {
                teardown::defer_object_if_last(slots.buffer, pending);
            }
            Self::FinalizationRegistry(mut slots) => {
                teardown::defer_if_last(&mut slots.cleanup_callback, pending);
                for mut cell in slots.cells {
                    teardown::defer_if_last(&mut cell.holdings, pending);
                }
            }
            Self::DisposableStack(slots) => {
                for mut resource in slots.resources {
                    teardown::defer_if_last(&mut resource.value, pending);
                    teardown::defer_if_last(&mut resource.method, pending);
                }
            }
            Self::Promise(mut slots) => {
                teardown::defer_if_last(&mut slots.result, pending);
                for mut reaction in slots.reactions {
                    teardown::defer_if_last(&mut reaction.handler, pending);
                    match reaction.target {
                        PromiseReactionTarget::NativePromise(promise) => {
                            teardown::defer_object_if_last(promise, pending);
                        }
                        PromiseReactionTarget::Functions {
                            mut resolve,
                            mut reject,
                        } => {
                            teardown::defer_if_last(&mut resolve, pending);
                            teardown::defer_if_last(&mut reject, pending);
                        }
                    }
                }
            }
            Self::ArrayIterator(mut slots) => {
                teardown::defer_if_last(&mut slots.target, pending);
            }
            Self::RegExpStringIterator(mut slots) => {
                teardown::defer_if_last(&mut slots.regexp, pending);
            }
            Self::WrapForValidIterator(mut slots) => {
                teardown::defer_if_last(&mut slots.iterator, pending);
                teardown::defer_if_last(&mut slots.next, pending);
            }
            Self::IteratorHelper(helper) => {
                if let Some(mut helper) = Rc::into_inner(helper) {
                    IteratorHelperSlots::defer_state_children(helper.state.get_mut(), pending);
                }
            }
        }
    }

    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::Boolean(_)
            | Self::Number(_)
            | Self::BigInt(_)
            | Self::RegExp(_)
            | Self::StringIterator(_)
            | Self::WeakSet(_)
            | Self::WeakRef(_) => {}
            Self::Symbol(slots) => {
                if let Some(wrapped) = &slots.wrapped {
                    visitor.visit_object(wrapped);
                }
            }
            Self::DataView(slots) => {
                visitor.visit_object(&slots.buffer);
            }
            Self::WeakMap(slots) => {
                if visitor.follows_weak_map_values() {
                    for (_, value) in slots.entries_iter() {
                        visitor.visit_value(value);
                    }
                }
            }
            Self::FinalizationRegistry(slots) => {
                visitor.visit_value(&slots.cleanup_callback);
                for cell in &slots.cells {
                    visitor.visit_value(&cell.holdings);
                }
            }
            Self::DisposableStack(slots) => {
                for resource in &slots.resources {
                    visitor.visit_value(&resource.value);
                    visitor.visit_value(&resource.method);
                }
            }
            Self::Promise(slots) => {
                visitor.visit_value(&slots.result);
                for reaction in &slots.reactions {
                    visitor.visit_value(&reaction.handler);
                    match &reaction.target {
                        PromiseReactionTarget::NativePromise(promise) => {
                            visitor.visit_object(promise);
                        }
                        PromiseReactionTarget::Functions { resolve, reject } => {
                            visitor.visit_value(resolve);
                            visitor.visit_value(reject);
                        }
                    }
                }
            }
            Self::ArrayIterator(slots) => {
                visitor.visit_value(&slots.target);
            }
            Self::MapIterator(slots) => {
                visitor.visit_map(&slots.map);
            }
            Self::SetIterator(slots) => {
                visitor.visit_set(&slots.set);
            }
            Self::RegExpStringIterator(slots) => {
                visitor.visit_value(&slots.regexp);
            }
            Self::WrapForValidIterator(slots) => {
                visitor.visit_value(&slots.iterator);
                visitor.visit_value(&slots.next);
            }
            Self::IteratorHelper(helper) => {
                visitor.visit_iterator_helper(helper);
            }
        }
    }

    pub(super) fn may_hold_gc_edges(&self) -> bool {
        match self {
            Self::Boolean(_)
            | Self::Number(_)
            | Self::BigInt(_)
            | Self::RegExp(_)
            | Self::StringIterator(_)
            | Self::WeakSet(_)
            | Self::WeakRef(_) => false,
            Self::Symbol(slots) => slots.wrapped.is_some(),
            Self::DataView(_)
            | Self::WeakMap(_)
            | Self::FinalizationRegistry(_)
            | Self::DisposableStack(_)
            | Self::Promise(_)
            | Self::ArrayIterator(_)
            | Self::MapIterator(_)
            | Self::SetIterator(_)
            | Self::RegExpStringIterator(_)
            | Self::WrapForValidIterator(_)
            | Self::IteratorHelper(_) => true,
        }
    }

    pub(super) fn clear_cycle_edges(&mut self, pending: &mut Vec<Value>) {
        self.defer_children(pending);
        *self = Self::Boolean(false);
    }
}

impl ObjectRef {
    fn set_builtin_slot(&self, slot: BuiltinSlot) {
        if slot.may_hold_gc_edges() {
            self.ensure_gc_registered();
        }
        match self.0.cold.get() {
            None => {
                let _ = self.0.cold.set(ColdPayload::new_slot(slot));
            }
            Some(ColdPayload::Slot(data)) => {
                *data.slot.borrow_mut() = slot;
            }
            Some(_) => {
                *self.0.cold().builtin_slot.borrow_mut() = Some(slot);
            }
        }
    }

    #[inline(always)]
    fn with_builtin_slot<R>(&self, f: impl FnOnce(&BuiltinSlot) -> Option<R>) -> Option<R> {
        match self.0.cold.get()? {
            ColdPayload::Slot(data) => f(&data.slot.borrow()),
            ColdPayload::General(cold) => f(cold.builtin_slot.borrow().as_ref()?),
            ColdPayload::Date(data) => f(data.extra()?.builtin_slot.borrow().as_ref()?),
            ColdPayload::String(data) => f(data.extra()?.builtin_slot.borrow().as_ref()?),
            ColdPayload::TypedArray(data) => f(data.extra()?.builtin_slot.borrow().as_ref()?),
        }
    }

    #[inline(always)]
    fn with_builtin_slot_mut<R>(&self, f: impl FnOnce(&mut BuiltinSlot) -> Option<R>) -> Option<R> {
        match self.0.cold.get()? {
            ColdPayload::Slot(data) => f(&mut data.slot.borrow_mut()),
            ColdPayload::General(cold) => f(cold.builtin_slot.borrow_mut().as_mut()?),
            ColdPayload::Date(data) => f(data.extra()?.builtin_slot.borrow_mut().as_mut()?),
            ColdPayload::String(data) => f(data.extra()?.builtin_slot.borrow_mut().as_mut()?),
            ColdPayload::TypedArray(data) => f(data.extra()?.builtin_slot.borrow_mut().as_mut()?),
        }
    }

    pub(crate) fn set_boolean_data(&self, value: bool) {
        self.set_builtin_slot(BuiltinSlot::Boolean(value));
    }

    pub(crate) fn boolean_data(&self) -> Option<bool> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::Boolean(value) => Some(*value),
            _ => None,
        })
    }

    pub(crate) fn set_number_data(&self, value: f64) {
        self.set_builtin_slot(BuiltinSlot::Number(value));
    }

    pub(crate) fn number_data(&self) -> Option<f64> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::Number(value) => Some(*value),
            _ => None,
        })
    }

    pub(crate) fn set_bigint_data(&self, value: crate::value::BigIntRef) {
        self.set_builtin_slot(BuiltinSlot::BigInt(value));
    }

    pub(crate) fn bigint_data(&self) -> Option<crate::value::BigIntRef> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::BigInt(value) => Some(value.clone()),
            _ => None,
        })
    }

    pub(crate) fn set_symbol_slots(
        &self,
        description: Option<JsString>,
        wrapped: Option<ObjectRef>,
    ) {
        self.set_builtin_slot(BuiltinSlot::Symbol(SymbolSlots {
            description,
            wrapped,
        }));
    }

    pub(crate) fn symbol_description(&self) -> Option<JsString> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::Symbol(slots) => slots.description.clone(),
            _ => None,
        })
    }

    pub(crate) fn symbol_wrapped(&self) -> Option<ObjectRef> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::Symbol(slots) => slots.wrapped.clone(),
            _ => None,
        })
    }

    pub(crate) fn set_regexp_slots(&self, source: JsString, flags: JsString) {
        self.set_builtin_slot(BuiltinSlot::RegExp(RegExpSlots { source, flags }));
    }

    pub(crate) fn regexp_slots(&self) -> Option<(JsString, JsString)> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::RegExp(slots) => Some((slots.source.clone(), slots.flags.clone())),
            _ => None,
        })
    }

    pub(crate) fn is_regexp_object(&self) -> bool {
        self.with_builtin_slot(|slot| matches!(slot, BuiltinSlot::RegExp(_)).then_some(()))
            .is_some()
    }

    pub(crate) fn set_data_view_slots(&self, slots: DataViewSlots) {
        self.set_builtin_slot(BuiltinSlot::DataView(slots));
    }

    pub(crate) fn data_view_slots(&self) -> Option<DataViewSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::DataView(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn is_data_view_object(&self) -> bool {
        self.with_builtin_slot(|slot| matches!(slot, BuiltinSlot::DataView(_)).then_some(()))
            .is_some()
    }

    pub(crate) fn init_weak_map(&self) {
        self.set_builtin_slot(BuiltinSlot::WeakMap(
            crate::weak_map::WeakMapSlots::default(),
        ));
    }

    pub(crate) fn is_weak_map(&self) -> bool {
        self.with_builtin_slot(|slot| matches!(slot, BuiltinSlot::WeakMap(_)).then_some(()))
            .is_some()
    }

    pub(crate) fn with_weak_map<R>(
        &self,
        f: impl FnOnce(&crate::weak_map::WeakMapSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::WeakMap(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn with_weak_map_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::weak_map::WeakMapSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::WeakMap(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn init_weak_set(&self) {
        self.set_builtin_slot(BuiltinSlot::WeakSet(
            crate::weak_set::WeakSetSlots::default(),
        ));
    }

    pub(crate) fn is_weak_set(&self) -> bool {
        self.with_builtin_slot(|slot| matches!(slot, BuiltinSlot::WeakSet(_)).then_some(()))
            .is_some()
    }

    pub(crate) fn with_weak_set_mut<R>(
        &self,
        f: impl FnOnce(&mut crate::weak_set::WeakSetSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::WeakSet(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn set_weak_ref_target(&self, target: WeakTarget) {
        self.set_builtin_slot(BuiltinSlot::WeakRef(target));
    }

    pub(crate) fn weak_ref_target(&self) -> Option<WeakTarget> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::WeakRef(target) => Some(target.clone()),
            _ => None,
        })
    }

    pub(crate) fn init_finalization_registry(&self, cleanup_callback: Value) {
        self.set_builtin_slot(BuiltinSlot::FinalizationRegistry(
            FinalizationRegistrySlots {
                cleanup_callback,
                cells: Vec::new(),
                cleanup_queued: false,
            },
        ));
    }

    pub(crate) fn is_finalization_registry(&self) -> bool {
        self.with_builtin_slot(|slot| {
            matches!(slot, BuiltinSlot::FinalizationRegistry(_)).then_some(())
        })
        .is_some()
    }

    pub(crate) fn with_finalization_registry_mut<R>(
        &self,
        f: impl FnOnce(&mut FinalizationRegistrySlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::FinalizationRegistry(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn init_disposable_stack(&self, is_async: bool, resources: Vec<DisposableResource>) {
        self.set_builtin_slot(BuiltinSlot::DisposableStack(DisposableStackSlots {
            is_async,
            disposed: false,
            resources,
        }));
    }

    pub(crate) fn with_disposable_stack<R>(
        &self,
        is_async: bool,
        f: impl FnOnce(&DisposableStackSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::DisposableStack(slots) if slots.is_async == is_async => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn with_disposable_stack_mut<R>(
        &self,
        is_async: bool,
        f: impl FnOnce(&mut DisposableStackSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::DisposableStack(slots) if slots.is_async == is_async => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn init_promise_if_absent(&self) {
        if !self.is_promise_object() {
            self.set_builtin_slot(BuiltinSlot::Promise(PromiseSlots {
                state: PromiseState::Pending,
                result: Value::undefined(),
                reactions: Vec::new(),
            }));
        }
    }

    pub(crate) fn is_promise_object(&self) -> bool {
        self.with_builtin_slot(|slot| matches!(slot, BuiltinSlot::Promise(_)).then_some(()))
            .is_some()
    }

    pub(crate) fn promise_state_and_result(&self) -> Option<(PromiseState, Value)> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::Promise(slots) => Some((slots.state, slots.result.clone())),
            _ => None,
        })
    }

    pub(crate) fn add_promise_reaction(&self, reaction: PromiseReaction) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::Promise(slots) => {
                slots.reactions.push(reaction);
                Some(())
            }
            _ => None,
        });
    }

    pub(crate) fn settle_promise_slots(
        &self,
        state: PromiseState,
        result: Value,
    ) -> Option<Vec<PromiseReaction>> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::Promise(slots) if slots.state == PromiseState::Pending => {
                slots.state = state;
                slots.result = result;
                Some(std::mem::take(&mut slots.reactions))
            }
            _ => None,
        })
    }

    pub(crate) fn set_array_iterator_slots(&self, slots: ArrayIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::ArrayIterator(slots));
    }

    pub(crate) fn array_iterator_slots(&self) -> Option<ArrayIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::ArrayIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn update_array_iterator_slots(&self, f: impl FnOnce(&mut ArrayIteratorSlots)) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::ArrayIterator(slots) => {
                f(slots);
                Some(())
            }
            _ => None,
        });
    }

    #[inline(always)]
    pub(crate) fn with_array_iterator_slots_mut<R>(
        &self,
        f: impl FnOnce(&mut ArrayIteratorSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::ArrayIterator(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn set_string_iterator_slots(&self, slots: StringIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::StringIterator(slots));
    }

    pub(crate) fn string_iterator_slots(&self) -> Option<StringIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::StringIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn update_string_iterator_slots(&self, f: impl FnOnce(&mut StringIteratorSlots)) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::StringIterator(slots) => {
                f(slots);
                Some(())
            }
            _ => None,
        });
    }

    #[inline(always)]
    pub(crate) fn with_string_iterator_slots_mut<R>(
        &self,
        f: impl FnOnce(&mut StringIteratorSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::StringIterator(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn set_map_iterator_slots(&self, slots: MapIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::MapIterator(slots));
    }

    pub(crate) fn map_iterator_slots(&self) -> Option<MapIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::MapIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn update_map_iterator_slots(&self, f: impl FnOnce(&mut MapIteratorSlots)) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::MapIterator(slots) => {
                f(slots);
                Some(())
            }
            _ => None,
        });
    }

    #[inline(always)]
    pub(crate) fn with_map_iterator_slots_mut<R>(
        &self,
        f: impl FnOnce(&mut MapIteratorSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::MapIterator(slots) => Some(f(slots)),
            _ => None,
        })
    }

    pub(crate) fn set_set_iterator_slots(&self, slots: SetIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::SetIterator(slots));
    }

    pub(crate) fn set_iterator_slots(&self) -> Option<SetIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::SetIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn update_set_iterator_slots(&self, f: impl FnOnce(&mut SetIteratorSlots)) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::SetIterator(slots) => {
                f(slots);
                Some(())
            }
            _ => None,
        });
    }

    #[inline(always)]
    pub(crate) fn with_set_iterator_slots_mut<R>(
        &self,
        f: impl FnOnce(&mut SetIteratorSlots) -> R,
    ) -> Option<R> {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::SetIterator(slots) => Some(f(slots)),
            _ => None,
        })
    }

    /// Returns the intrinsic prototype kind if this object carries a built-in
    /// synchronous iterator slot (`Array`, `String`, `Map`, or `Set`).
    #[inline(always)]
    pub(crate) fn builtin_iterator_intrinsic(
        &self,
    ) -> Option<crate::context::RealmPrototypeIntrinsic> {
        use crate::context::RealmPrototypeIntrinsic as R;
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::ArrayIterator(_) => Some(R::ArrayIterator),
            BuiltinSlot::StringIterator(_) => Some(R::StringIterator),
            BuiltinSlot::MapIterator(_) => Some(R::MapIterator),
            BuiltinSlot::SetIterator(_) => Some(R::SetIterator),
            _ => None,
        })
    }

    pub(crate) fn set_regexp_string_iterator_slots(&self, slots: RegExpStringIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::RegExpStringIterator(slots));
    }

    pub(crate) fn regexp_string_iterator_slots(&self) -> Option<RegExpStringIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::RegExpStringIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn mark_regexp_string_iterator_done(&self) {
        self.with_builtin_slot_mut(|slot| match slot {
            BuiltinSlot::RegExpStringIterator(slots) => {
                slots.done = true;
                Some(())
            }
            _ => None,
        });
    }

    pub(crate) fn set_wrap_for_valid_iterator_slots(&self, slots: WrapForValidIteratorSlots) {
        self.set_builtin_slot(BuiltinSlot::WrapForValidIterator(slots));
    }

    pub(crate) fn wrap_for_valid_iterator_slots(&self) -> Option<WrapForValidIteratorSlots> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::WrapForValidIterator(slots) => Some(slots.clone()),
            _ => None,
        })
    }

    pub(crate) fn init_iterator_helper(&self, state: IteratorHelperState) {
        self.set_builtin_slot(BuiltinSlot::IteratorHelper(Rc::new(IteratorHelperSlots {
            done: Cell::new(false),
            executing: Cell::new(false),
            started: Cell::new(false),
            state: RefCell::new(state),
        })));
    }

    pub(crate) fn iterator_helper_slots(&self) -> Option<Rc<IteratorHelperSlots>> {
        self.with_builtin_slot(|slot| match slot {
            BuiltinSlot::IteratorHelper(slots) => Some(slots.clone()),
            _ => None,
        })
    }
}
