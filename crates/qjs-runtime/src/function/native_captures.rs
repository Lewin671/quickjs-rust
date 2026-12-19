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

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        use crate::value::teardown::{defer_array_if_last, defer_if_last, defer_object_if_last};
        match self {
            Self::None => {}
            Self::ArrayFromAsync(state) => {
                if let Some(state) = std::rc::Rc::into_inner(state) {
                    state.into_inner().release_into(pending);
                }
            }
            Self::RegExpPrototype(obj)
            | Self::PromiseCapability(obj)
            | Self::AsyncGenerator(obj) => {
                defer_object_if_last(obj, pending);
            }
            Self::PromisePrototypes(c) => {
                defer_object_if_last(c.promise, pending);
                if let Some(obj) = c.object {
                    defer_object_if_last(obj, pending);
                }
                if let Some(mut err) = c.aggregate_error {
                    defer_if_last(&mut err, pending);
                }
            }
            Self::PromiseElement(mut c) => {
                defer_array_if_last(c.values, pending);
                defer_object_if_last(c.remaining, pending);
                defer_object_if_last(c.already_called, pending);
                defer_if_last(&mut c.settle, pending);
                if let Some(mut err) = c.aggregate_error {
                    defer_if_last(&mut err, pending);
                }
            }
            Self::PromiseResolving {
                mut promise,
                already_resolved,
            } => {
                defer_if_last(&mut promise, pending);
                defer_object_if_last(already_resolved, pending);
            }
            Self::PromiseFinally {
                mut handler,
                mut constructor,
            } => {
                defer_if_last(&mut handler, pending);
                defer_if_last(&mut constructor, pending);
            }
            Self::PromiseFinallyValue(mut value) => {
                defer_if_last(&mut value, pending);
            }
            Self::AsyncFunction {
                context,
                result_promise,
            } => {
                defer_object_if_last(context, pending);
                defer_object_if_last(result_promise, pending);
            }
            Self::AsyncFromSync {
                mut iterator,
                mut next,
            } => {
                defer_if_last(&mut iterator, pending);
                if let Some(next) = &mut next {
                    defer_if_last(next, pending);
                }
            }
            Self::AsyncFromSyncValue {
                capability,
                mut close_iterator,
                ..
            } => {
                defer_object_if_last(capability, pending);
                if let Some(iter) = &mut close_iterator {
                    defer_if_last(iter, pending);
                }
            }
        }
    }
}
