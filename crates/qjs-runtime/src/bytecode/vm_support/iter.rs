//! Iterator-protocol and destructuring helper ops.

use std::collections::HashMap;

use crate::{
    ArrayRef, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    call_function_slice, is_truthy, object, object_prototype, property_value, property_value_key,
    symbol,
};

use crate::bytecode::frame_bank::store_bool_slot;
use crate::bytecode::ir::ObjectRestExclusion;
use crate::bytecode::util::is_object_value;
use crate::bytecode::vm::Vm;
use crate::bytecode::vm_iter_fast::{
    FastStepOutcome, try_read_ordinary_iter_result, try_step_builtin_iterator,
};
use crate::bytecode::vm_result::ResumeMode;

/// The outcome of one pass through the `yield*` delegation op.
pub(in crate::bytecode) enum DelegateStep {
    Suspend(Value),
    Return(Value),
    Await(Value),
    AwaitReturn(Value),
    AwaitReturnValue(Value),
    Continue,
}

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn get_iterator(
        &mut self,
        dst: u16,
        src: u16,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.with_context(|env| iterator_for_value(value, env));
        if let Some(iterator) = self.handle_runtime_result(result)? {
            self.write_reg(dst, iterator);
        }
        Ok(())
    }

    pub(in crate::bytecode) fn get_async_iterator(
        &mut self,
        dst: u16,
        src: u16,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result =
            self.with_context(|env| crate::async_generator::get_async_iterator(value, env));
        if let Some(iterator) = self.handle_runtime_result(result)? {
            self.write_reg(dst, iterator);
        }
        Ok(())
    }

    pub(in crate::bytecode) fn async_iterator_complete(
        &mut self,
        dst: u16,
        src: u16,
        done_slot: usize,
    ) -> Result<(), RuntimeError> {
        let result = self.take_reg(src);
        self.store_local(done_slot, Value::boolean(true))?;
        if !is_object_value(&result) {
            let error: Result<(), RuntimeError> = Err(RuntimeError {
                thrown: None,
                message: "TypeError: iterator result is not an object".to_owned(),
            });
            self.handle_runtime_result(error)?;
            return Ok(());
        }
        let done = self.with_context(|env| {
            property_value(result.clone(), "done", env).map(|value| is_truthy(&value))
        });
        let Some(done) = self.handle_runtime_result(done)? else {
            return Ok(());
        };
        self.store_local(done_slot, Value::boolean(done))?;
        if done {
            self.write_reg(dst, Value::undefined());
            return Ok(());
        }
        let value = self.with_context(|env| property_value(result, "value", env));
        if let Some(value) = self.handle_runtime_result(value)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    pub(in crate::bytecode) fn iterator_step(
        &mut self,
        dst: u16,
        iter_slot: usize,
        next_slot: usize,
        done_slot: usize,
    ) -> Result<(), RuntimeError> {
        let fast_done = self.active.fast_assign_slot_hot(done_slot);
        let exhausted = if fast_done {
            self.regs()[done_slot].as_boolean()
        } else {
            self.load_local(done_slot)?.as_boolean()
        };
        // A pattern with elements left asks again; the iterator must not hear
        // of it. (Stepping an exhausted built-in, as the inline path does, is
        // not observable.)
        if exhausted == Some(true) {
            self.write_reg(dst, Value::undefined());
            return Ok(());
        }
        if fast_done {
            store_bool_slot(&mut self.regs_mut()[done_slot], true);
        } else {
            self.store_local(done_slot, Value::boolean(true))?;
        }
        let result = if self.active.fast_read_slot_hot(iter_slot)
            && self.active.fast_read_slot_hot(next_slot)
        {
            let regs = self.regs();
            if regs[next_slot].as_function().and_then(|f| f.native_kind())
                == Some(crate::NativeFunction::GeneratorPrototypeNext)
                && let crate::ValueView::Object(gen_obj) = regs[iter_slot].view()
            {
                let gen_obj = gen_obj.clone();
                self.resume_generator_step(&gen_obj)
            } else {
                let iterator = crate::bytecode::frame_bank::clone_value_fast(&regs[iter_slot]);
                let next = crate::bytecode::frame_bank::clone_value_fast(&regs[next_slot]);
                self.iterator_step_value(&iterator, &next)
            }
        } else {
            let iterator = self.load_local(iter_slot)?;
            let next = self.load_local(next_slot)?;
            self.iterator_step_value(&iterator, &next)
        };
        match self.handle_runtime_result(result)? {
            Some(Some(value)) => {
                if fast_done && self.active.fast_assign_slot_hot(done_slot) {
                    store_bool_slot(&mut self.regs_mut()[done_slot], false);
                } else {
                    self.store_local(done_slot, Value::boolean(false))?;
                }
                self.write_reg(dst, value);
            }
            Some(None) => self.write_reg(dst, Value::undefined()),
            None => {}
        }
        Ok(())
    }

    fn resume_generator_step(
        &mut self,
        gen_obj: &ObjectRef,
    ) -> Result<Option<Value>, RuntimeError> {
        match crate::bytecode::vm_generator::resume_generator_with_runtime(
            gen_obj,
            crate::bytecode::vm_generator::Resume::Next(Value::undefined()),
            self.runtime,
        )? {
            crate::bytecode::vm_generator::GeneratorOutcome::Yield(value) => Ok(Some(value)),
            crate::bytecode::vm_generator::GeneratorOutcome::Return(_)
            | crate::bytecode::vm_generator::GeneratorOutcome::ReturnAlreadyAwaited(_) => Ok(None),
            crate::bytecode::vm_generator::GeneratorOutcome::YieldDelegate(result) => {
                self.extract_iterator_result(result)
            }
            crate::bytecode::vm_generator::GeneratorOutcome::Await(_) => Err(RuntimeError {
                thrown: None,
                message: "unexpected await in synchronous generator".to_owned(),
            }),
        }
    }

    fn iterator_step_value(
        &mut self,
        iterator: &Value,
        next: &Value,
    ) -> Result<Option<Value>, RuntimeError> {
        if let Some(native_kind) = next.as_function().and_then(|f| f.native_kind()) {
            if native_kind == crate::NativeFunction::GeneratorPrototypeNext {
                if let crate::ValueView::Object(gen_obj) = iterator.view() {
                    return self.resume_generator_step(gen_obj);
                }
            } else {
                match try_step_builtin_iterator(iterator, next, self.realm()) {
                    FastStepOutcome::Value(value) => return Ok(Some(value)),
                    FastStepOutcome::Done => return Ok(None),
                    FastStepOutcome::Fallback => {}
                }
            }
        }
        let result = self
            .with_context(|call_env| call_function_slice(next, iterator.clone(), &[], call_env))?;
        self.extract_iterator_result(result)
    }

    fn extract_iterator_result(&mut self, result: Value) -> Result<Option<Value>, RuntimeError> {
        if !is_iterator_result_object(&result) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: iterator result is not an object".to_owned(),
            });
        }
        if let Some(outcome) = try_read_ordinary_iter_result(&result, self.realm().atoms()) {
            return Ok(outcome);
        }
        let done = self.with_context(|env| {
            property_value(result.clone(), "done", env).map(|value| is_truthy(&value))
        });
        if done? {
            return Ok(None);
        }
        let value = self.with_context(|env| property_value(result, "value", env));
        Ok(Some(value?))
    }

    pub(in crate::bytecode) fn iterator_rest(
        &mut self,
        dst: u16,
        iter_reg: u16,
        next_reg: u16,
        done_slot: usize,
    ) -> Result<(), RuntimeError> {
        let next = self.take_reg(next_reg);
        let iterator = self.take_reg(iter_reg);
        if matches!(
            (self.load_local(done_slot)?).view(),
            crate::ValueView::Boolean(true)
        ) {
            let array = ArrayRef::new(self.realm(), Vec::new());
            self.write_reg(dst, Value::array(array));
            return Ok(());
        }
        self.store_local(done_slot, Value::boolean(true))?;
        let result = self.with_context(|env| iterator_rest_values(&iterator, &next, env));
        if let Some(values) = self.handle_runtime_result(result)? {
            let array = ArrayRef::new(self.realm(), values);
            self.write_reg(dst, Value::array(array));
        }
        Ok(())
    }

    pub(in crate::bytecode) fn iterator_close(
        &mut self,
        src: u16,
        swallow: bool,
    ) -> Result<(), RuntimeError> {
        let iterator = self.take_reg(src);
        let result = self.with_context(|env| close_iterator(&iterator, env));
        if swallow {
            return Ok(());
        }
        self.handle_runtime_result(result)?;
        Ok(())
    }

    pub(in crate::bytecode) fn object_rest_excluding(
        &mut self,
        dst: u16,
        src: u16,
        excluded: &[ObjectRestExclusion],
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let mut excluded_keys = Vec::with_capacity(excluded.len());
        for exclusion in excluded {
            match exclusion {
                ObjectRestExclusion::Literal(key) => {
                    excluded_keys.push(PropertyKey::String(key.clone()));
                }
                ObjectRestExclusion::Local(slot) => {
                    let value = self.load_local(*slot)?;
                    excluded_keys.push(self.coerce_property_key(value)?);
                }
            }
        }
        let result = self.with_context(|env| {
            object::enumerable_property_entries_excluding(value, &excluded_keys, env)
        });
        let Some(entries) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        let prototype = self.cached_object_prototype();
        let rest = ObjectRef::with_prototype(HashMap::new(), prototype, self.realm().atoms());
        for (key, value) in entries {
            match key {
                PropertyKey::Index(idx) => {
                    rest.define_index_property(idx, Property::enumerable(value));
                }
                PropertyKey::String(key) => rest.set_js_string(&key, value),
                PropertyKey::Symbol(symbol) => {
                    rest.define_symbol_property(symbol, Property::enumerable(value));
                }
            }
        }
        self.write_reg(dst, Value::object(rest));
        Ok(())
    }

    pub(in crate::bytecode) fn yield_delegate(
        &mut self,
        reg: u16,
        iterator_slot: usize,
        next_slot: usize,
        async_delegate: bool,
    ) -> Result<DelegateStep, RuntimeError> {
        let mode = match self.take_resume_mode() {
            Some(mode) => mode,
            None => {
                let Some((iterator, next)) = self.init_delegate_iterator(reg, async_delegate)?
                else {
                    return Ok(DelegateStep::Continue);
                };
                self.store_local(iterator_slot, iterator)?;
                self.store_local(next_slot, next)?;
                ResumeMode::Next(Value::undefined())
            }
        };
        let iterator = self.load_local(iterator_slot)?;

        match mode {
            ResumeMode::Throw(value) => self.delegate_throw(reg, &iterator, value, async_delegate),
            ResumeMode::Return(value) => self.delegate_return(&iterator, value, async_delegate),
            ResumeMode::Next(value) => {
                let next = self.load_local(next_slot)?;
                let outcome = self.call_inner(&next, &iterator, value);
                if async_delegate {
                    return self.await_inner(outcome);
                }
                match self.classify_inner(outcome, false)? {
                    Some(InnerStep::Suspend(result)) => Ok(self.suspend_delegate(result)),
                    Some(InnerStep::Done(value)) => {
                        self.write_reg(reg, value);
                        Ok(DelegateStep::Continue)
                    }
                    None => Ok(DelegateStep::Continue),
                }
            }
            ResumeMode::Awaited(value) => match self.classify_inner(Ok(value), async_delegate)? {
                Some(InnerStep::Suspend(result)) => Ok(self.suspend_delegate(result)),
                Some(InnerStep::Done(value)) => {
                    self.write_reg(reg, value);
                    Ok(DelegateStep::Continue)
                }
                None => Ok(DelegateStep::Continue),
            },
            ResumeMode::AwaitRejected(value) => {
                self.throw_value(value)?;
                Ok(DelegateStep::Continue)
            }
            ResumeMode::AwaitedReturn(value) => {
                match self.classify_inner(Ok(value), async_delegate)? {
                    Some(InnerStep::Suspend(result)) => Ok(self.suspend_delegate(result)),
                    Some(InnerStep::Done(value)) => self.complete_delegate_return(value),
                    None => Ok(DelegateStep::Continue),
                }
            }
            ResumeMode::AwaitReturnRejected(value) => {
                self.throw_value(value)?;
                Ok(DelegateStep::Continue)
            }
            ResumeMode::AwaitedReturnValue(value) => self.complete_delegate_return(value),
            ResumeMode::AwaitReturnValueRejected(value) => {
                self.throw_value(value)?;
                Ok(DelegateStep::Continue)
            }
        }
    }

    #[inline(never)]
    fn init_delegate_iterator(
        &mut self,
        reg: u16,
        async_delegate: bool,
    ) -> Result<Option<(Value, Value)>, RuntimeError> {
        let iterable = self.take_reg(reg);
        let resolved =
            self.with_context(|env| resolve_delegate_iterator(iterable, async_delegate, env));
        self.handle_runtime_result(resolved)
    }

    fn await_inner(
        &mut self,
        outcome: Result<Value, RuntimeError>,
    ) -> Result<DelegateStep, RuntimeError> {
        let Some(value) = self.handle_runtime_result(outcome)? else {
            return Ok(DelegateStep::Continue);
        };
        self.set_ip(self.ip() - 1);
        Ok(DelegateStep::Await(value))
    }

    #[cold]
    #[inline(never)]
    fn delegate_throw(
        &mut self,
        reg: u16,
        iterator: &Value,
        value: Value,
        async_delegate: bool,
    ) -> Result<DelegateStep, RuntimeError> {
        let method = self.with_context(|env| get_iterator_method(iterator, "throw", env));
        let Some(method) = self.handle_runtime_result(method)? else {
            return Ok(DelegateStep::Continue);
        };
        if method.is_nullish() {
            let close_result = self.with_context(|env| close_iterator(iterator, env));
            if self.handle_runtime_result(close_result)?.is_none() {
                return Ok(DelegateStep::Continue);
            }
            let result: Result<(), RuntimeError> = Err(RuntimeError {
                thrown: None,
                message: "TypeError: the iterator does not provide a 'throw' method".to_owned(),
            });
            self.handle_runtime_result(result)?;
            return Ok(DelegateStep::Continue);
        }
        let outcome = self.call_inner(&method, iterator, value);
        if async_delegate {
            return self.await_inner(outcome);
        }
        match self.classify_inner(outcome, false)? {
            Some(InnerStep::Suspend(result)) => Ok(self.suspend_delegate(result)),
            Some(InnerStep::Done(value)) => {
                self.write_reg(reg, value);
                Ok(DelegateStep::Continue)
            }
            None => Ok(DelegateStep::Continue),
        }
    }

    #[cold]
    #[inline(never)]
    fn delegate_return(
        &mut self,
        iterator: &Value,
        value: Value,
        async_delegate: bool,
    ) -> Result<DelegateStep, RuntimeError> {
        let method = self.with_context(|env| get_iterator_method(iterator, "return", env));
        let Some(method) = self.handle_runtime_result(method)? else {
            return Ok(DelegateStep::Continue);
        };
        if method.is_nullish() {
            if async_delegate {
                self.set_ip(self.ip() - 1);
                return Ok(DelegateStep::AwaitReturnValue(value));
            }
            return self.complete_delegate_return(value);
        }
        let outcome = self.call_inner(&method, iterator, value);
        if async_delegate {
            let Some(value) = self.handle_runtime_result(outcome)? else {
                return Ok(DelegateStep::Continue);
            };
            self.set_ip(self.ip() - 1);
            return Ok(DelegateStep::AwaitReturn(value));
        }
        match self.classify_inner(outcome, false)? {
            Some(InnerStep::Suspend(result)) => Ok(self.suspend_delegate(result)),
            Some(InnerStep::Done(value)) => self.complete_delegate_return(value),
            None => Ok(DelegateStep::Continue),
        }
    }

    fn complete_delegate_return(&mut self, value: Value) -> Result<DelegateStep, RuntimeError> {
        match self.return_value(value)? {
            Some(returned) => Ok(DelegateStep::Return(returned)),
            None => Ok(DelegateStep::Continue),
        }
    }

    fn call_inner(
        &mut self,
        method: &Value,
        iterator: &Value,
        argument: Value,
    ) -> Result<Value, RuntimeError> {
        // Generator prototype resume methods attach their own detached
        // `FrameStorage` and never push onto the outer generator's stack, so
        // delegating `yield*` between generators skips `ParkedVmContext` and
        // preserves native recursion depth.
        if matches!(
            method.view(),
            crate::ValueView::Function(func)
                if func.bound.is_none()
                    && matches!(
                        func.native,
                        Some(
                            crate::function::NativeFunction::GeneratorPrototypeNext
                                | crate::function::NativeFunction::GeneratorPrototypeReturn
                                | crate::function::NativeFunction::GeneratorPrototypeThrow
                        )
                    )
        ) {
            let mut env = self.context();
            return call_function(
                method.clone(),
                iterator.clone(),
                vec![argument],
                &mut env,
                false,
            );
        }
        self.call_inner_parked(method, iterator, argument)
    }

    #[cold]
    #[inline(never)]
    fn call_inner_parked(
        &mut self,
        method: &Value,
        iterator: &Value,
        argument: Value,
    ) -> Result<Value, RuntimeError> {
        let mut ctx = self.context();
        call_function(
            method.clone(),
            iterator.clone(),
            vec![argument],
            &mut ctx,
            false,
        )
    }

    #[inline(never)]
    fn classify_inner(
        &mut self,
        outcome: Result<Value, RuntimeError>,
        async_delegate: bool,
    ) -> Result<Option<InnerStep>, RuntimeError> {
        let validated = outcome.and_then(|result| {
            if is_object_value(&result) {
                Ok(result)
            } else {
                Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: iterator result is not an object".to_owned(),
                })
            }
        });
        let Some(result) = self.handle_runtime_result(validated)? else {
            return Ok(None);
        };
        let done = self
            .with_context(|env| property_value(result.clone(), "done", env).map(|v| is_truthy(&v)));
        let Some(done) = self.handle_runtime_result(done)? else {
            return Ok(None);
        };
        if done || async_delegate {
            let value = self.with_context(|env| property_value(result.clone(), "value", env));
            let Some(value) = self.handle_runtime_result(value)? else {
                return Ok(None);
            };
            if !done {
                let env = self.context();
                return Ok(Some(InnerStep::Suspend(iterator_result(
                    value,
                    false,
                    &env,
                    env.realm().atoms(),
                ))));
            }
            Ok(Some(InnerStep::Done(value)))
        } else {
            Ok(Some(InnerStep::Suspend(result)))
        }
    }

    fn suspend_delegate(&mut self, result: Value) -> DelegateStep {
        self.set_ip(self.ip() - 1);
        DelegateStep::Suspend(result)
    }

    pub(in crate::bytecode) fn require_object_coercible(
        &mut self,
        reg: u16,
    ) -> Result<(), RuntimeError> {
        if self.peek_reg(reg).is_nullish() {
            let result: Result<(), RuntimeError> = Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot destructure undefined or null".to_owned(),
            });
            self.handle_runtime_result(result)?;
        }
        Ok(())
    }
}

fn iterator_result(
    value: Value,
    done: bool,
    env: &crate::context::Context<'_>,
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    let object = ObjectRef::with_prototype(HashMap::new(), object_prototype(env), domain);
    object.define_property("value".to_owned(), Property::enumerable(value));
    object.define_property(
        "done".to_owned(),
        Property::enumerable(Value::boolean(done)),
    );
    Value::object(object)
}

enum InnerStep {
    Suspend(Value),
    Done(Value),
}

fn resolve_delegate_iterator(
    value: Value,
    async_delegate: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, Value), RuntimeError> {
    let iterator = if async_delegate {
        crate::async_generator::get_async_iterator(value, env)?
    } else {
        iterator_for_value(value, env)?
    };
    let next = property_value(iterator.clone(), "next", env)?;
    Ok((iterator, next))
}

fn get_iterator_method(
    iterator: &Value,
    name: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let method = property_value(iterator.clone(), name, env)?;
    if method.is_nullish() {
        return Ok(Value::undefined());
    }
    if !crate::function::is_callable_value(&method) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: iterator '{name}' is not a function"),
        });
    }
    Ok(method)
}

pub(crate) fn sync_iterator_for_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    iterator_for_value(value, env)
}

fn iterator_for_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if value.is_nullish() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: value is not iterable".to_owned(),
        });
    }
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "iterator symbol is unavailable".to_owned(),
        });
    };
    let method = property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    if !crate::function::is_callable_value(&method) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: value is not iterable".to_owned(),
        });
    }
    let iterator = call_function(method, value, Vec::new(), env, false)?;
    if !is_object_value(&iterator) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator method must return an object".to_owned(),
        });
    }
    Ok(iterator)
}

fn is_iterator_result_object(value: &Value) -> bool {
    is_object_value(value)
        && !matches!(value.view(), crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object))
}

fn iterator_step_value(
    iterator: &Value,
    next: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    match try_step_builtin_iterator(iterator, next, env.realm()) {
        FastStepOutcome::Value(value) => return Ok(Some(value)),
        FastStepOutcome::Done => return Ok(None),
        FastStepOutcome::Fallback => {}
    }
    if let Some(crate::NativeFunction::GeneratorPrototypeNext) =
        next.as_function().and_then(|f| f.native_kind())
        && let crate::ValueView::Object(gen_obj) = iterator.view()
    {
        return match crate::bytecode::vm_generator::resume_generator(
            gen_obj,
            crate::bytecode::vm_generator::Resume::Next(Value::undefined()),
            env,
        )? {
            crate::bytecode::vm_generator::GeneratorOutcome::Yield(value) => Ok(Some(value)),
            crate::bytecode::vm_generator::GeneratorOutcome::Return(_)
            | crate::bytecode::vm_generator::GeneratorOutcome::ReturnAlreadyAwaited(_) => Ok(None),
            crate::bytecode::vm_generator::GeneratorOutcome::YieldDelegate(result) => {
                extract_iterator_result_with_env(result, env)
            }
            crate::bytecode::vm_generator::GeneratorOutcome::Await(_) => Err(RuntimeError {
                thrown: None,
                message: "unexpected await in synchronous generator".to_owned(),
            }),
        };
    }
    let result = call_function_slice(next, iterator.clone(), &[], env)?;
    extract_iterator_result_with_env(result, env)
}

fn extract_iterator_result_with_env(
    result: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    if !is_iterator_result_object(&result) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator result is not an object".to_owned(),
        });
    }
    if let Some(outcome) = try_read_ordinary_iter_result(&result, env.realm().atoms()) {
        return Ok(outcome);
    }
    if is_truthy(&property_value(result.clone(), "done", env)?) {
        return Ok(None);
    }
    Ok(Some(property_value(result, "value", env)?))
}

fn iterator_rest_values(
    iterator: &Value,
    next: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut values = Vec::new();
    while let Some(value) = iterator_step_value(iterator, next, env)? {
        values.push(value);
    }
    Ok(values)
}

fn close_iterator(
    iterator: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let return_method = property_value(iterator.clone(), "return", env)?;
    if return_method.is_nullish() {
        return Ok(());
    }
    let result = call_function(return_method, iterator.clone(), Vec::new(), env, false)?;
    if is_object_value(&result) {
        return Ok(());
    }
    Err(RuntimeError {
        thrown: None,
        message: "TypeError: iterator return result must be an object".to_owned(),
    })
}
