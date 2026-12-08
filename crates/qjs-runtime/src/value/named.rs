//! Pure named lookup outcomes shared by every IC consumer. Probing never
//! installs lazy properties, allocates payloads, interns keys, or runs JS.
#[cfg(test)]
use super::OwnDataPropertyWrite;
use super::layout::{LayoutVersion, NamedStore, StructuralDependency};
use super::{ArrayWeakRef, ObjectWeakRef};
use crate::property::atom::{IcPolicy, KeyLease};
use crate::{ArrayRef, Function, ObjectRef, Property, Prototype, Value};

#[derive(Clone, Copy)]
pub(crate) enum NamedTarget<'a> {
    Object(&'a ObjectRef),
    Array(&'a ArrayRef),
    Function(&'a Function),
    Map(&'a super::MapRef),
    Set(&'a super::SetRef),
}
#[derive(Clone, Debug)]
pub(crate) enum WeakTarget {
    Object(ObjectWeakRef),
    Array(ArrayWeakRef),
    Function(crate::function::FunctionWeakRef),
    Map(super::map::MapWeakRef),
    Set(super::set::SetWeakRef),
}
impl WeakTarget {
    pub(crate) fn upgrade(&self) -> Option<Value> {
        match self {
            Self::Object(w) => w.upgrade().map(Value::object),
            Self::Array(w) => w.upgrade().map(Value::array),
            Self::Function(w) => w.upgrade().map(Value::function),
            Self::Map(w) => w.upgrade().map(Value::map),
            Self::Set(w) => w.upgrade().map(Value::set),
        }
    }
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn identity(&self) -> (u8, usize) {
        match self {
            Self::Object(w) => (0, w.address()),
            Self::Array(w) => (4, w.address()),
            Self::Function(w) => (5, w.address()),
            Self::Map(w) => (7, w.address()),
            Self::Set(w) => (8, w.address()),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Virtual {
    ArrayLength,
    FunctionName,
    FunctionLength,
    FunctionPrototype,
    FunctionCaller,
    FunctionArguments,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Probe {
    Data { slot: u32, writable: bool },
    Accessor { slot: u32 },
    Virtual(Virtual),
    Missing,
    Exotic,
}
impl Value {
    /// These own exotic properties cannot be replaced by a JS descriptor.
    /// Conditional/accessor hooks retain their guarded semantic path.
    #[inline(always)]
    pub(crate) fn unconditional_named_js_hook(&self, name: &crate::JsString) -> Option<Value> {
        if !name.eq_str("length") {
            return None;
        }
        if let Some(array) = self.as_array() {
            Some(Self::number(array.len() as f64))
        } else {
            self.as_js_string()
                .map(|text| Self::number(text.len_units() as f64))
        }
    }

    #[inline(always)]
    pub(crate) fn with_named_target<R>(&self, f: impl FnOnce(NamedTarget<'_>) -> R) -> Option<R> {
        Some(match self.view() {
            crate::ValueView::Object(o) => f(NamedTarget::Object(o)),
            crate::ValueView::Array(a) => f(NamedTarget::Array(a)),
            crate::ValueView::Function(fun) => f(NamedTarget::Function(fun)),
            crate::ValueView::Map(m) => f(NamedTarget::Map(m)),
            crate::ValueView::Set(s) => f(NamedTarget::Set(s)),
            _ => return None,
        })
    }
}
impl<'a> NamedTarget<'a> {
    fn object(self) -> Option<&'a ObjectRef> {
        match self {
            Self::Object(o) => Some(o),
            Self::Map(m) => Some(m.object_ref()),
            Self::Set(s) => Some(s.object_ref()),
            _ => None,
        }
    }
    pub(crate) fn kind(self) -> Option<u8> {
        Some(match self {
            Self::Object(o) => return o.named_kind(),
            Self::Array(_) => 4,
            Self::Function(_) => 5,
            Self::Map(_) => 7,
            Self::Set(_) => 8,
        })
    }
    #[inline(always)]
    pub(crate) fn with_store<R>(self, f: impl FnOnce(&NamedStore) -> R) -> Option<R> {
        if let Some(o) = self.object() {
            return Some(o.with_named(f));
        }
        match self {
            Self::Array(a) => a.with_named(|s| s.map(f)),
            Self::Function(fun) => fun.with_named(|s| s.map(f)),
            _ => unreachable!(),
        }
    }
    pub(crate) fn policy(self) -> IcPolicy {
        if let Some(o) = self.object() {
            return o.with_named(|s| s.domain().ic_policy());
        }
        match self {
            Self::Array(a) => a.named_policy(),
            Self::Function(f) => f.property_domain().ic_policy(),
            _ => unreachable!(),
        }
    }
    pub(crate) fn version(self) -> Option<LayoutVersion> {
        match self {
            Self::Array(a) => Some(a.named_version()),
            Self::Function(f) => f.named_version(),
            _ => self.with_store(NamedStore::version),
        }
    }
    pub(crate) fn matches_version(self, v: &LayoutVersion) -> bool {
        match self {
            Self::Array(a) => a.named_matches(v),
            Self::Function(f) => f.named_matches(v),
            _ => self.with_store(|s| s.matches_version(v)).unwrap_or(false),
        }
    }
    /// Shared cache tokens need only identity on published receivers. A Full
    /// authority cleared/rebased to a seed still needs the general cold guard.
    #[inline(always)]
    pub(crate) fn matches_shared_version(self, v: &LayoutVersion) -> bool {
        debug_assert!(v.is_shared());
        if let Some(object) = self.object() {
            return object
                .with_named(|store| store.matches_shared_identity(v) || store.matches_version(v));
        }
        self.matches_version(v)
    }
    pub(crate) fn chain_dependency(self) -> Option<StructuralDependency> {
        match self {
            Self::Object(o) => o.chain_dependency(),
            Self::Map(m) => m.object_ref().chain_dependency(),
            Self::Set(s) => s.object_ref().chain_dependency(),
            Self::Array(a) => a.chain_dependency(),
            Self::Function(f) => f.chain_dependency(),
        }
    }
    pub(crate) fn prototype(self) -> Option<Prototype> {
        match self {
            Self::Array(a) => a.prototype_slot(),
            Self::Function(f) => f.effective_internal_prototype(),
            _ => self.object().and_then(ObjectRef::prototype_slot),
        }
    }
    pub(crate) fn downgrade(self) -> WeakTarget {
        match self {
            Self::Object(o) => WeakTarget::Object(o.downgrade()),
            Self::Array(a) => WeakTarget::Array(a.downgrade()),
            Self::Function(f) => WeakTarget::Function(f.downgrade()),
            Self::Map(m) => WeakTarget::Map(m.downgrade()),
            Self::Set(s) => WeakTarget::Set(s.downgrade()),
        }
    }
    pub(crate) fn owns_key(self, key: &KeyLease) -> bool {
        if let Some(o) = self.object() {
            return o.with_named(|s| key.belongs_to(s.domain()));
        }
        match self {
            Self::Array(a) => a.with_key_domain(|d| key.belongs_to(d)),
            Self::Function(f) => key.belongs_to(f.property_domain()),
            _ => false,
        }
    }
    pub(crate) fn find_js_key(self, name: &crate::JsString) -> Option<KeyLease> {
        if let Some(o) = self.object() {
            return o.with_named(|s| name.property_key_lease(s.domain()));
        }
        match self {
            Self::Array(a) => a.with_key_domain(|d| name.property_key_lease(d)),
            Self::Function(f) => name.property_key_lease(f.property_domain()),
            _ => None,
        }
    }
    pub(crate) fn probe_js(self, name: &crate::JsString, key: Option<&KeyLease>) -> Probe {
        let Some(kind) = self.kind() else {
            return Probe::Exotic;
        };
        if let crate::value::StringUnits::Latin1(bytes) = name.units() {
            match self {
                Self::Object(o)
                    if kind != 0
                        && ((o.is_typed_array_exotic()
                            && name
                                .as_ascii()
                                .and_then(crate::typed_array::canonical_numeric_index)
                                .is_some())
                            || (o.is_array_prototype_exotic() && bytes == b"length")
                            || ((o.is_array_prototype_exotic() || kind == 3)
                                && crate::value::array_index_from_latin1_bytes(bytes)
                                    .is_some())) =>
                {
                    return Probe::Exotic;
                }
                Self::Array(_) if bytes == b"length" => {
                    return Probe::Virtual(Virtual::ArrayLength);
                }
                Self::Array(_) if crate::value::array_index_from_latin1_bytes(bytes).is_some() => {
                    return Probe::Exotic;
                }
                Self::Function(f) => {
                    if let Some(hook) = f.virtual_named_probe_bytes(bytes) {
                        return Probe::Virtual(hook);
                    }
                }
                _ => {}
            }
        }
        let probe = self
            .with_store(|s| {
                let normalized;
                let key = match key {
                    Some(k) if k.belongs_to(s.domain()) => k,
                    _ => {
                        let Some(k) = name.property_key_lease(s.domain()) else {
                            return Probe::Missing;
                        };
                        normalized = k;
                        &normalized
                    }
                };
                s.probe_slot(key)
            })
            .unwrap_or(Probe::Missing);
        if probe == Probe::Missing
            && let Self::Function(f) = self
            && f.has_compat_caller()
            && let crate::value::StringUnits::Latin1(bytes) = name.units()
        {
            if bytes == b"caller" {
                return Probe::Virtual(Virtual::FunctionCaller);
            }
            if bytes == b"arguments" {
                return Probe::Virtual(Virtual::FunctionArguments);
            }
        }
        probe
    }
    /// Called only after shape or prototype-cell validation proves this kind.
    #[inline(always)]
    pub(crate) fn load_matched_data(self, v: &LayoutVersion, slot: u32) -> Option<Value> {
        self.with_store(|s| {
            s.matches_own_version(v)
                .then(|| s.load_guarded_data(slot as usize))
                .flatten()
        })?
    }
    #[inline]
    pub(crate) fn first_prototype_data(self, v: &LayoutVersion, slot: u32) -> Option<Value> {
        if let Some(o) = self.object() {
            let proto = o.with_named(|s| s.matches_version(v).then(|| s.prototype()).flatten())?;
            return proto.load_guarded_data(slot);
        }
        match self {
            Self::Array(a) => a.first_prototype_data(v, slot),
            Self::Function(f) => f.first_prototype_data(v, slot),
            _ => None,
        }
    }
    #[inline(always)]
    #[cfg(test)]
    pub(crate) fn write_matched_data(
        self,
        v: &LayoutVersion,
        slot: u32,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        let write = |s: &mut NamedStore| {
            if s.matches_own_version(v) && s.overwrite_guarded_data(slot as usize, value.clone()) {
                Some(OwnDataPropertyWrite::Written)
            } else {
                None
            }
        };
        if let Some(o) = self.object() {
            return o.with_named_mut_store(|s| {
                if s.matches_own_version(v)
                    && s.overwrite_guarded_data(slot as usize, value.clone())
                {
                    Some(OwnDataPropertyWrite::Written)
                } else {
                    None
                }
            });
        }
        match self {
            Self::Array(a) => a.with_named_mut(write),
            Self::Function(f) => f.with_named_mut(write),
            _ => None,
        }
    }
    #[inline(always)]
    pub(crate) fn load_data(self, slot: u32) -> Option<Value> {
        self.with_store(|s| s.load_guarded_data(slot as usize))?
    }
    pub(crate) fn load_accessor(self, slot: u32) -> Option<Property> {
        self.with_store(|s| s.accessor_at(slot as usize))?
    }
    pub(crate) fn virtual_value(self, hook: Virtual) -> Option<Value> {
        match (self, hook) {
            (Self::Array(a), Virtual::ArrayLength) => Some(Value::number(a.len() as f64)),
            (Self::Function(f), _) => f.virtual_named_value(hook),
            _ => None,
        }
    }
}
