//! A stack borrow of runtime services and one activation. This facade is never
//! cloned, stored or retained; callbacks receive a child activation and reborrow.
use super::{ActivationBorrow, ActivationContext, DirectEvalSite, RuntimeServices};
use crate::{Value, native::CallInfo};

#[derive(Clone, Copy)]
pub(crate) struct NativeSite<'a> {
    pub(crate) info: &'a CallInfo<'a>,
    pub(crate) target: Option<&'a Value>,
    pub(crate) direct_eval: Option<&'a DirectEvalSite<'a>>,
}

pub(crate) struct Context<'a> {
    pub(crate) runtime: &'a mut RuntimeServices,
    pub(crate) activation: ActivationBorrow<'a>,
    pub(crate) native: Option<&'a NativeSite<'a>>,
}
impl Context<'_> {
    pub(crate) fn reborrow(&mut self) -> Context<'_> {
        Context {
            runtime: self.runtime,
            activation: self.activation.reborrow(),
            native: self.native,
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn realm(&self) -> &super::Realm {
        match &self.native {
            Some(site) => site.info.callee.creation_realm(),
            None => {
                &self
                    .activation
                    .creation_context_ref(&self.runtime.active_storage)
                    .realm
            }
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn creation_context_ref(&self) -> &std::rc::Rc<super::CreationContext> {
        match &self.native {
            Some(site) if site.direct_eval.is_none() => site.info.callee.creation_context(),
            _ => self
                .activation
                .creation_context_ref(&self.runtime.active_storage),
        }
    }
    #[inline]
    pub(crate) fn caller(&self) -> &ActivationContext {
        self.activation.ensure(&self.runtime.active_storage)
    }
    #[inline]
    pub(crate) fn caller_mut(&mut self) -> &mut ActivationContext {
        self.activation.ensure_mut(&mut self.runtime.active_storage)
    }
    pub(crate) fn new_target(&self) -> Option<&Value> {
        self.native.as_ref().and_then(|site| site.target)
    }
    pub(crate) fn with_native<'a>(&'a mut self, site: &'a NativeSite<'a>) -> Context<'a> {
        Context {
            runtime: self.runtime,
            activation: self.activation.reborrow(),
            native: Some(site),
        }
    }
    #[inline]
    pub(crate) fn check_call_entry(&self) -> Result<(), crate::RuntimeError> {
        self.runtime
            .stack_policy
            .check_call_entry(self.creation_context_ref())?;
        self.runtime.group.maybe_collect_for_sync_debt();
        Ok(())
    }

    #[inline]
    pub(crate) fn poll_interrupt(&self) -> Result<(), crate::RuntimeError> {
        self.runtime.stack_policy.poll_interrupt()
    }
}
