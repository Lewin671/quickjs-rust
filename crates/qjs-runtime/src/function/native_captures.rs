//! Immutable native closure payloads. Each operation family selects a product
//! type; ordinary native functions retain no payload allocation or name table.
use crate::{ArrayRef, ObjectRef, Value};

#[derive(Clone, Default)]
pub(crate) enum NativeCaptures {
    #[default]
    None,
    RegExpPrototype(ObjectRef),
    PromisePrototypes(PromisePrototypeCaptures),
    PromiseElement(PromiseElementCaptures),
    PromiseCapability(ObjectRef),
    PromiseResolving {
        promise: Value,
        already_resolved: ObjectRef,
    },
    PromiseFinally {
        handler: Value,
        constructor: Value,
    },
    PromiseFinallyValue(Value),
    AsyncFunction {
        context: ObjectRef,
        result_promise: ObjectRef,
    },
    AsyncGenerator(ObjectRef),
    AsyncFromSync {
        iterator: Value,
        next: Option<Value>,
    },
    AsyncFromSyncValue {
        capability: ObjectRef,
        done: bool,
        close_iterator: Option<Value>,
    },
    ArrayFromAsync(std::rc::Rc<std::cell::RefCell<crate::array::ArrayFromAsyncState>>),
}

#[derive(Clone)]
pub(crate) struct PromisePrototypeCaptures {
    pub(crate) promise: ObjectRef,
    pub(crate) object: Option<ObjectRef>,
    pub(crate) aggregate_error: Option<Value>,
}

#[derive(Clone)]
pub(crate) struct PromiseElementCaptures {
    pub(crate) index: usize,
    pub(crate) values: ArrayRef,
    pub(crate) remaining: ObjectRef,
    pub(crate) already_called: ObjectRef,
    pub(crate) settle: Value,
    pub(crate) aggregate_error: Option<Value>,
}

impl NativeCaptures {
    pub(crate) fn promise_prototypes(&self) -> Option<&PromisePrototypeCaptures> {
        match self {
            Self::PromisePrototypes(captures) => Some(captures),
            _ => None,
        }
    }
    pub(crate) fn promise_element(&self) -> Option<&PromiseElementCaptures> {
        match self {
            Self::PromiseElement(captures) => Some(captures),
            _ => None,
        }
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::None => {}
            Self::ArrayFromAsync(state) => {
                visitor.visit_array_from_async(state);
            }
            Self::RegExpPrototype(obj)
            | Self::PromiseCapability(obj)
            | Self::AsyncGenerator(obj) => {
                visitor.visit_object(obj);
            }
            Self::PromisePrototypes(c) => {
                visitor.visit_object(&c.promise);
                if let Some(obj) = &c.object {
                    visitor.visit_object(obj);
                }
                if let Some(err) = &c.aggregate_error {
                    visitor.visit_value(err);
                }
            }
            Self::PromiseElement(c) => {
                visitor.visit_array(&c.values);
                visitor.visit_object(&c.remaining);
                visitor.visit_object(&c.already_called);
                visitor.visit_value(&c.settle);
                if let Some(err) = &c.aggregate_error {
                    visitor.visit_value(err);
                }
            }
            Self::PromiseResolving {
                promise,
                already_resolved,
            } => {
                visitor.visit_value(promise);
                visitor.visit_object(already_resolved);
            }
            Self::PromiseFinally {
                handler,
                constructor,
            } => {
                visitor.visit_value(handler);
                visitor.visit_value(constructor);
            }
            Self::PromiseFinallyValue(value) => {
                visitor.visit_value(value);
            }
            Self::AsyncFunction {
                context,
                result_promise,
            } => {
                visitor.visit_object(context);
                visitor.visit_object(result_promise);
            }
            Self::AsyncFromSync { iterator, next } => {
                visitor.visit_value(iterator);
                if let Some(next) = next {
                    visitor.visit_value(next);
                }
            }
            Self::AsyncFromSyncValue {
                capability,
                close_iterator,
                ..
            } => {
                visitor.visit_object(capability);
                if let Some(iter) = close_iterator {
                    visitor.visit_value(iter);
                }
            }
        }
    }
}
