//! Prototype-only constants. Chain cells protect values; RC payloads are weak
//! so a cache cannot keep its holder, method, accessor closure or realm alive.
use super::*;
use crate::value::{BigIntWeakRef, WeakAccessorState, WeakJsString, layout::NamedStore};

#[derive(Clone, Debug)]
pub(crate) enum ConstantValue {
    Function(crate::function::FunctionWeakRef),
    Number(f64),
    Boolean(bool),
    Null,
    Undefined,
    String(WeakJsString),
    BigInt(BigIntWeakRef),
    Target(WeakTarget),
    Proxy(crate::proxy::ProxyWeakRef),
}
impl ConstantValue {
    fn new(value: &Value) -> Self {
        match value.view() {
            crate::ValueView::Function(f) => Self::Function(f.downgrade()),
            crate::ValueView::Number(n) => Self::Number(n),
            crate::ValueView::Boolean(b) => Self::Boolean(b),
            crate::ValueView::Null => Self::Null,
            crate::ValueView::Undefined => Self::Undefined,
            crate::ValueView::String(s) => Self::String(s.downgrade()),
            crate::ValueView::BigInt(n) => Self::BigInt(n.downgrade()),
            crate::ValueView::Proxy(p) => Self::Proxy(p.downgrade()),
            _ => Self::Target(
                value
                    .with_named_target(|t| t.downgrade())
                    .expect("named value"),
            ),
        }
    }
    #[inline(always)]
    fn load(&self) -> Option<Value> {
        Some(match self {
            Self::Function(f) => Value::function(f.upgrade()?),
            Self::Number(n) => Value::number(*n),
            Self::Boolean(b) => Value::boolean(*b),
            Self::Null => Value::null(),
            Self::Undefined => Value::undefined(),
            Self::String(s) => Value::string(s.upgrade()?),
            Self::BigInt(n) => Value::bigint_ref(n.upgrade()?),
            Self::Proxy(p) => Value::proxy(p.upgrade()?),
            Self::Target(t) => return t.upgrade(),
        })
    }
}
#[derive(Clone, Debug)]
pub(crate) enum Constant {
    Data(ConstantValue),
    Accessor {
        pair: WeakAccessorState,
        enumerable: bool,
        configurable: bool,
        native_getter: Option<crate::function::NativeFunction>,
    },
}
impl Constant {
    pub(super) fn admit(holder: &WeakTarget, probe: Probe) -> Option<Self> {
        if !matches!(probe, Probe::Data { .. } | Probe::Accessor { .. }) {
            return None;
        }
        holder.upgrade()?.with_named_target(|target| {
            if !target.with_store(NamedStore::prototype_values_stable)? {
                return None;
            }
            Some(match fetch_probe(target, probe)? {
                ReadOutcome::Value(value) => Self::Data(ConstantValue::new(&value)),
                ReadOutcome::Accessor(property) => {
                    let native_getter = property
                        .getter()
                        .and_then(Value::as_function)
                        .and_then(crate::Function::native_kind);
                    Self::Accessor {
                        pair: property.weak_accessors()?,
                        enumerable: property.enumerable,
                        configurable: property.configurable,
                        native_getter,
                    }
                }
            })
        })?
    }
    #[inline(always)]
    pub(super) fn has_native_getter(&self, expected: crate::function::NativeFunction) -> bool {
        matches!(
            self,
            Self::Accessor {
                pair,
                native_getter,
                ..
            } if *native_getter == Some(expected) && pair.is_alive()
        )
    }
    #[inline(always)]
    pub(super) fn accessor_half(&self, half: AccessorHalf) -> Option<crate::Function> {
        match self {
            Self::Accessor { pair, .. } => pair.half(half),
            Self::Data(_) => None,
        }
    }
    #[inline(always)]
    pub(crate) fn data(&self) -> Option<Value> {
        match self {
            Self::Data(value) => value.load(),
            _ => None,
        }
    }
    /// Copies a cached prototype constant directly into `dst` without
    /// returning an intermediate `Option<Value>` across `sret`.
    #[inline(always)]
    pub(super) fn copy_data_into(&self, dst: &mut Value) -> bool {
        let Self::Data(value) = self else {
            return false;
        };
        match value {
            ConstantValue::Function(f) => {
                let Some(f) = f.upgrade() else { return false };
                crate::bytecode::frame_bank::store_slot(dst, Value::function(f));
                true
            }
            ConstantValue::Number(n) => {
                crate::bytecode::frame_bank::store_number_slot(dst, *n);
                true
            }
            ConstantValue::Boolean(b) => {
                crate::bytecode::frame_bank::store_bool_slot(dst, *b);
                true
            }
            ConstantValue::Null => {
                crate::bytecode::frame_bank::store_slot(dst, Value::null());
                true
            }
            ConstantValue::Undefined => {
                crate::bytecode::frame_bank::clear_slot(dst);
                true
            }
            ConstantValue::String(s) => {
                let Some(s) = s.upgrade() else { return false };
                crate::bytecode::frame_bank::store_slot(dst, Value::string(s));
                true
            }
            ConstantValue::BigInt(n) => {
                let Some(n) = n.upgrade() else { return false };
                crate::bytecode::frame_bank::store_slot(dst, Value::bigint_ref(n));
                true
            }
            ConstantValue::Proxy(p) => {
                let Some(p) = p.upgrade() else { return false };
                crate::bytecode::frame_bank::store_slot(dst, Value::proxy(p));
                true
            }
            ConstantValue::Target(t) => {
                let Some(v) = t.upgrade() else { return false };
                crate::bytecode::frame_bank::store_slot(dst, v);
                true
            }
        }
    }
    pub(super) fn fetch(&self) -> Option<ReadOutcome> {
        Some(match self {
            Self::Data(value) => ReadOutcome::Value(value.load()?),
            Self::Accessor {
                pair,
                enumerable,
                configurable,
                ..
            } => ReadOutcome::Accessor(pair.upgrade(*enumerable, *configurable)?),
        })
    }
}
