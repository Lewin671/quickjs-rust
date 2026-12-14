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
                ReadOutcome::Accessor(property) => Self::Accessor {
                    pair: property.weak_accessors()?,
                    enumerable: property.enumerable,
                    configurable: property.configurable,
                },
            })
        })?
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
        let next = match value {
            ConstantValue::Function(f) => {
                let Some(f) = f.upgrade() else { return false };
                Value::function(f)
            }
            ConstantValue::Number(n) => Value::number(*n),
            ConstantValue::Boolean(b) => Value::boolean(*b),
            ConstantValue::Null => Value::null(),
            ConstantValue::Undefined => Value::undefined(),
            ConstantValue::String(s) => {
                let Some(s) = s.upgrade() else { return false };
                Value::string(s)
            }
            ConstantValue::BigInt(n) => {
                let Some(n) = n.upgrade() else { return false };
                Value::bigint_ref(n)
            }
            ConstantValue::Proxy(p) => {
                let Some(p) = p.upgrade() else { return false };
                Value::proxy(p)
            }
            ConstantValue::Target(t) => {
                let Some(v) = t.upgrade() else { return false };
                v
            }
        };
        let old = std::mem::replace(dst, next);
        crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
        true
    }
    pub(super) fn fetch(&self) -> Option<ReadOutcome> {
        Some(match self {
            Self::Data(value) => ReadOutcome::Value(value.load()?),
            Self::Accessor {
                pair,
                enumerable,
                configurable,
            } => ReadOutcome::Accessor(pair.upgrade(*enumerable, *configurable)?),
        })
    }
}
