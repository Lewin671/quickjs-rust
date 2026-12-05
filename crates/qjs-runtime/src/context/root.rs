//! Explicit host/test roots. Internal calls borrow Context and never use this
//! builder to manufacture a native/coercion environment.
use super::{ActivationContext, Context, CreationContext, ExecutionMode, Realm, RuntimeServices};
use crate::{GLOBAL_THIS_BINDING, ObjectRef, Value};
use std::collections::HashMap;

pub(crate) struct HostRoot {
    // Drop `activation` before `runtime` so the root `CreationContext`/`Realm`
    // handle is released before `RuntimeServices::drop` triggers orphan GC.
    pub(crate) activation: ActivationContext,
    pub(crate) runtime: RuntimeServices,
}
impl HostRoot {
    pub(crate) fn new(realm: Realm) -> Self {
        let runtime = RuntimeServices::for_realm(&realm);
        let activation =
            ActivationContext::new(CreationContext::root(realm), ExecutionMode::Script);
        Self {
            activation,
            runtime,
        }
    }
    pub(crate) fn script() -> Self {
        let atoms = crate::property::atom::AtomDomain::new();
        let global = Value::object(ObjectRef::new(HashMap::new(), &atoms));
        let mut values = HashMap::new();
        values.insert(GLOBAL_THIS_BINDING.into(), global.clone());
        values.insert("undefined".into(), Value::undefined());
        let mut root = Self::new(super::new_realm_sharing_atoms(values, atoms));
        crate::initialize_builtins(&mut root.context(), &global);
        root
    }
    pub(crate) fn context(&mut self) -> Context<'_> {
        Context {
            runtime: &mut self.runtime,
            activation: (&mut self.activation).into(),
            native: None,
        }
    }
    pub(crate) fn into_parts(self) -> (RuntimeServices, ActivationContext) {
        (self.runtime, self.activation)
    }
}
