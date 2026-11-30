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
        match value {
            Value::Object(v) => Some(Self::Object(v.downgrade())),
            Value::Array(v) => Some(Self::Array(v.downgrade())),
            Value::Function(v) => Some(Self::Function(v.downgrade())),
            Value::Proxy(v) => Some(Self::Proxy(v.downgrade())),
            Value::Map(v) => Some(Self::Map(v.downgrade())),
            Value::Set(v) => Some(Self::Set(v.downgrade())),
            Value::Number(_)
            | Value::BigInt(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Null
            | Value::Undefined => None,
        }
    }

    pub(crate) fn upgrade(&self) -> Option<Value> {
        match self {
            Self::Object(v) => v.upgrade().map(Value::Object),
            Self::Array(v) => v.upgrade().map(Value::Array),
            Self::Function(v) => v.upgrade().map(Value::Function),
            Self::Proxy(v) => v.upgrade().map(Value::Proxy),
            Self::Map(v) => v.upgrade().map(Value::Map),
            Self::Set(v) => v.upgrade().map(Value::Set),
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
        match value {
            Value::Object(v) => Some((1, v.address())),
            Value::Array(v) => Some((2, v.address())),
            Value::Function(v) => Some((3, Function::address(v))),
            Value::Proxy(v) => Some((4, v.address())),
            Value::Map(v) => Some((5, v.address())),
            Value::Set(v) => Some((6, v.address())),
            Value::Number(_)
            | Value::BigInt(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Null
            | Value::Undefined => None,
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
        match (self, value) {
            (Self::Object(w), Value::Object(v)) => w.address() == v.address(),
            (Self::Array(w), Value::Array(v)) => w.address() == v.address(),
            (Self::Function(w), Value::Function(v)) => w.address() == v.address(),
            (Self::Proxy(w), Value::Proxy(v)) => w.address() == v.address(),
            (Self::Map(w), Value::Map(v)) => w.address() == v.address(),
            (Self::Set(w), Value::Set(v)) => w.address() == v.address(),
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
