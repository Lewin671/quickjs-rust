//! Unified non-owning weak handle for JS reference values (`CanBeHeldWeakly`).
//!
//! Each `WeakTarget` wraps a typed `std::rc::Weak<T>`. While the `WeakTarget`
//! remains in a `WeakMap`, `WeakSet`, or `FinalizationRegistry`, the underlying
//! `RcBox<T>` shell cannot be deallocated or have its address reused by any new
//! allocation (`weak_count >= 1`). Pairing `(kind_tag, address)` hashing with
//! `Weak::ptr_eq` and `is_alive()` (`strong_count() > 0`) eliminates ABA reuse
//! hazards completely without inflating `ObjectData`.

use std::hash::{Hash, Hasher};

use crate::{Function, function::FunctionWeakRef, proxy::ProxyWeakRef};

use super::{ArrayWeakRef, ObjectWeakRef, Value, map::MapWeakRef, set::SetWeakRef};

#[derive(Clone, Debug)]
pub(crate) enum WeakTarget {
    Object(ObjectWeakRef),
    Array(ArrayWeakRef),
    Function(FunctionWeakRef),
    Proxy(ProxyWeakRef),
    Map(MapWeakRef),
    Set(SetWeakRef),
}

impl WeakTarget {
    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        match value.view() {
            crate::ValueView::Object(v) => Some(Self::Object(v.downgrade())),
            crate::ValueView::Array(v) => Some(Self::Array(v.downgrade())),
            crate::ValueView::Function(v) => Some(Self::Function(v.downgrade())),
            crate::ValueView::Proxy(v) => Some(Self::Proxy(v.downgrade())),
            crate::ValueView::Map(v) => Some(Self::Map(v.downgrade())),
            crate::ValueView::Set(v) => Some(Self::Set(v.downgrade())),
            crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::String(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined => None,
        }
    }

    pub(crate) fn upgrade(&self) -> Option<Value> {
        match self {
            Self::Object(v) => v.upgrade().map(Value::object),
            Self::Array(v) => v.upgrade().map(Value::array),
            Self::Function(v) => v.upgrade().map(Value::function),
            Self::Proxy(v) => v.upgrade().map(Value::proxy),
            Self::Map(v) => v.upgrade().map(Value::map),
            Self::Set(v) => v.upgrade().map(Value::set),
        }
    }

    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        match self {
            Self::Object(v) => v.strong_count(),
            Self::Array(v) => v.strong_count(),
            Self::Function(v) => v.strong_count(),
            Self::Proxy(v) => v.strong_count(),
            Self::Map(v) => v.strong_count(),
            Self::Set(v) => v.strong_count(),
        }
    }

    #[inline]
    pub(crate) fn is_alive(&self) -> bool {
        self.strong_count() > 0
    }

    #[inline]
    pub(crate) fn gc_slot(&self) -> u32 {
        match self {
            Self::Object(v) => v.gc_slot(),
            Self::Array(v) => v.gc_slot(),
            Self::Function(v) => v.gc_slot(),
            Self::Proxy(v) => v.gc_slot(),
            Self::Map(v) => v.gc_slot(),
            Self::Set(v) => v.gc_slot(),
        }
    }

    #[inline]
    pub(crate) fn value_gc_slot(value: &Value) -> u32 {
        if !value.is_heap_value() {
            return super::heap_rc::GC_SLOT_UNVISITED;
        }
        match value.view() {
            crate::ValueView::Object(v) => v.gc_slot(),
            crate::ValueView::Array(v) => v.gc_slot(),
            crate::ValueView::Function(v) => v.gc_slot(),
            crate::ValueView::Proxy(v) => v.gc_slot(),
            crate::ValueView::Map(v) => v.gc_slot(),
            crate::ValueView::Set(v) => v.gc_slot(),
            crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::String(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined => super::heap_rc::GC_SLOT_UNVISITED,
        }
    }

    #[inline]
    pub(crate) fn identity(&self) -> (u8, usize) {
        match self {
            Self::Object(v) => (1, v.address()),
            Self::Array(v) => (2, v.address()),
            Self::Function(v) => (3, v.address()),
            Self::Proxy(v) => (4, v.address()),
            Self::Map(v) => (5, v.address()),
            Self::Set(v) => (6, v.address()),
        }
    }

    #[inline]
    pub(crate) fn value_identity(value: &Value) -> Option<(u8, usize)> {
        match value.view() {
            crate::ValueView::Object(v) => Some((1, v.address())),
            crate::ValueView::Array(v) => Some((2, v.address())),
            crate::ValueView::Function(v) => Some((3, Function::address(v))),
            crate::ValueView::Proxy(v) => Some((4, v.address())),
            crate::ValueView::Map(v) => Some((5, v.address())),
            crate::ValueView::Set(v) => Some((6, v.address())),
            crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::String(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined => None,
        }
    }

    #[inline]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(l), Self::Object(r)) => l.ptr_eq(r),
            (Self::Array(l), Self::Array(r)) => l.ptr_eq(r),
            (Self::Function(l), Self::Function(r)) => l.ptr_eq(r),
            (Self::Proxy(l), Self::Proxy(r)) => l.ptr_eq(r),
            (Self::Map(l), Self::Map(r)) => l.ptr_eq(r),
            (Self::Set(l), Self::Set(r)) => l.ptr_eq(r),
            _ => false,
        }
    }

    #[inline]
    pub(crate) fn matches_value(&self, value: &Value) -> bool {
        if !self.is_alive() {
            return false;
        }
        match (self, value.view()) {
            (Self::Object(w), crate::ValueView::Object(v)) => w.address() == v.address(),
            (Self::Array(w), crate::ValueView::Array(v)) => w.address() == v.address(),
            (Self::Function(w), crate::ValueView::Function(v)) => w.address() == v.address(),
            (Self::Proxy(w), crate::ValueView::Proxy(v)) => w.address() == v.address(),
            (Self::Map(w), crate::ValueView::Map(v)) => w.address() == v.address(),
            (Self::Set(w), crate::ValueView::Set(v)) => w.address() == v.address(),
            _ => false,
        }
    }
}

impl PartialEq for WeakTarget {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other)
    }
}

impl Eq for WeakTarget {}

impl Hash for WeakTarget {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.identity().hash(state);
    }
}
