//! An activation owns call metadata inline until the first lexical retention.
//! Promotion moves that owner into one Rc and redirects the original; arrows
//! and eval share it. Only derived-this initialization mutates retained state.
use crate::{RuntimeError, Value, binding::BindingCell};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnerKind {
    Script,
    Module,
    Function,
    Field,
    StaticBlock,
}
impl OwnerKind {
    pub(crate) fn in_function(self) -> bool {
        matches!(self, Self::Function | Self::Field | Self::StaticBlock)
    }
    pub(crate) fn forbids_arguments(self) -> bool {
        matches!(self, Self::Field | Self::StaticBlock)
    }
}

#[derive(Debug)]
pub(crate) enum ThisBinding {
    Initialized(Value),
    Derived(BindingCell),
}
impl ThisBinding {
    pub(crate) fn read(&self) -> Result<Value, RuntimeError> {
        match self {
            Self::Initialized(value) => Ok(value.clone()),
            Self::Derived(cell) => cell.read().map_err(|_| RuntimeError {
                thrown: None,
                message: "ReferenceError: must call super constructor before accessing this".into(),
            }),
        }
    }
    pub(crate) fn derived_cell(&self) -> Option<BindingCell> {
        match self {
            Self::Derived(cell) => Some(cell.clone()),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct CallOwner {
    pub(crate) this: ThisBinding,
    /// Constructor/method/class state, absent for ordinary calls so their owner
    /// stays small to build, move and drop.
    pub(crate) class: Option<Box<ClassOwner>>,
    pub(crate) kind: OwnerKind,
}

/// The `new.target`, method home object, class heritage and derived constructor
/// an owner carries only when one of them exists.
#[derive(Debug, Default)]
pub(crate) struct ClassOwner {
    pub(crate) new_target: Option<Value>,
    pub(crate) home: Option<Value>,
    pub(crate) super_constructor: Option<Value>,
    pub(crate) active_constructor: Option<Value>,
}

impl CallOwner {
    #[inline]
    pub(crate) fn root(this: Value, kind: OwnerKind) -> Self {
        Self {
            this: ThisBinding::Initialized(this),
            class: None,
            kind,
        }
    }

    #[inline]
    pub(crate) fn new_target(&self) -> Option<&Value> {
        self.class.as_ref()?.new_target.as_ref()
    }

    #[inline]
    pub(crate) fn set_new_target(&mut self, new_target: Option<Value>) {
        if let Some(target) = new_target {
            self.class.get_or_insert_with(Box::default).new_target = Some(target);
        } else if let Some(class) = self.class.as_mut() {
            class.new_target = None;
        }
    }

    /// Records class state, allocating it only when some part exists.
    pub(crate) fn set_class_state(
        &mut self,
        home: Option<Value>,
        super_constructor: Option<Value>,
        active_constructor: Option<Value>,
    ) {
        if home.is_some() || super_constructor.is_some() || active_constructor.is_some() {
            let class = self.class.get_or_insert_with(Box::default);
            class.home = home;
            class.super_constructor = super_constructor;
            class.active_constructor = active_constructor;
        } else if let Some(class) = self.class.as_mut() {
            class.home = None;
            class.super_constructor = None;
            class.active_constructor = None;
        }
    }

    pub(crate) fn home(&self) -> Option<&Value> {
        self.class.as_ref()?.home.as_ref()
    }

    pub(crate) fn super_constructor(&self) -> Option<&Value> {
        self.class.as_ref()?.super_constructor.as_ref()
    }

    pub(crate) fn active_constructor(&self) -> Option<&Value> {
        self.class.as_ref()?.active_constructor.as_ref()
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match &self.this {
            ThisBinding::Initialized(value) => visitor.visit_value(value),
            ThisBinding::Derived(cell) => visitor.visit_binding_cell(cell),
        }
        if let Some(class) = &self.class {
            if let Some(target) = &class.new_target {
                visitor.visit_value(target);
            }
            if let Some(home) = &class.home {
                visitor.visit_value(home);
            }
            if let Some(super_ctor) = &class.super_constructor {
                visitor.visit_value(super_ctor);
            }
            if let Some(active_ctor) = &class.active_constructor {
                visitor.visit_value(active_ctor);
            }
        }
    }

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        use crate::value::teardown::defer_if_last;
        match self.this {
            ThisBinding::Initialized(mut value) => defer_if_last(&mut value, pending),
            ThisBinding::Derived(cell) => cell.release_into(pending),
        }
        if let Some(mut class) = self.class {
            if let Some(target) = &mut class.new_target {
                defer_if_last(target, pending);
            }
            if let Some(home) = &mut class.home {
                defer_if_last(home, pending);
            }
            if let Some(super_ctor) = &mut class.super_constructor {
                defer_if_last(super_ctor, pending);
            }
            if let Some(active_ctor) = &mut class.active_constructor {
                defer_if_last(active_ctor, pending);
            }
        }
    }
}

#[derive(Debug, Default)]
pub(crate) enum LexicalCallContext {
    #[default]
    None,
    Inline(CallOwner),
    Shared(Rc<CallOwner>),
}
impl LexicalCallContext {
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        match self {
            Self::None => {}
            Self::Inline(owner) => owner.release_into(pending),
            Self::Shared(owner) => {
                if let Some(owner) = Rc::into_inner(owner) {
                    owner.release_into(pending);
                }
            }
        }
    }
    pub(crate) fn owner(&self) -> Option<&CallOwner> {
        match self {
            Self::None => None,
            Self::Inline(owner) => Some(owner),
            Self::Shared(owner) => Some(owner),
        }
    }
    pub(crate) fn capture(&mut self) -> Option<Rc<CallOwner>> {
        match self {
            Self::None => None,
            Self::Shared(owner) => Some(owner.clone()),
            Self::Inline(_) => {
                let Self::Inline(owner) = std::mem::take(self) else {
                    unreachable!()
                };
                crate::diagnostics::count!(lexical_owner_allocations);
                let owner = Rc::new(owner);
                *self = Self::Shared(owner.clone());
                Some(owner)
            }
        }
    }
    pub(crate) fn shared_view(&mut self) -> Self {
        self.capture().map_or(Self::None, Self::Shared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn promotion_moves_one_owner_and_reuses_its_identity() {
        let mut call =
            LexicalCallContext::Inline(CallOwner::root(Value::number(3.0), OwnerKind::Function));
        let first = call.capture().unwrap();
        let second = call.capture().unwrap();
        assert!(Rc::ptr_eq(&first, &second));
        let LexicalCallContext::Shared(original) = &call else {
            panic!("owner not redirected");
        };
        assert!(Rc::ptr_eq(original, &first));
        assert_eq!(first.this.read(), Ok(Value::number(3.0)));
    }
    #[test]
    fn retained_derived_this_can_only_initialize_once() {
        let cell = BindingCell::with_metadata(
            crate::binding::BindingMetaRef::dynamic("this".into(), true, false),
            None,
        );
        let mut owner = CallOwner::root(Value::undefined(), OwnerKind::Function);
        owner.this = ThisBinding::Derived(cell.clone());
        let mut call = LexicalCallContext::Inline(owner);
        let captured = call.capture().unwrap();
        assert!(captured.this.read().is_err());
        cell.initialize(Value::number(8.0)).unwrap();
        assert_eq!(captured.this.read(), Ok(Value::number(8.0)));
        assert!(cell.initialize(Value::number(9.0)).is_err());
    }
}
