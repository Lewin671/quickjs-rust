//! Class evaluation for the interpreter: `Op::NewClass` (constructor,
//! heritage, methods, fields, static blocks) and the `super` property,
//! method and call operations.

use crate::{
    Function, JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    array_as_prototype_slot, function::CompiledUserFunction, function_own_js_property_descriptor,
    object, property_value, symbol::symbol_function_name_description, value::JsStringBuilder,
};
use crate::{
    call_field_initializer, construct_function, property_value_key_with_receiver,
    value_prototype_slot,
};

use super::frame_stack::FrameExit;
use super::ir::{
    Bytecode, ClassFieldDef, ClassFieldInitializerDef, ClassMethodDef, ClassMethodKind,
    ClassStaticBlockDef,
};
use super::named_property_cache::ReadOutcome;
use super::reg_code::NamedGetSite;
use super::vm::Vm;
use super::vm::accessor_ops::PropertyRead;

impl Vm<'_, '_> {
    /// Builds and installs a single method/accessor on the prototype (instance)
    /// or the constructor (static).
    pub(super) fn install_method(
        &mut self,
        method: &ClassMethodDef,
        key: PropertyKey,
        prototype: &ObjectRef,
        constructor_function: &Function,
        name: Option<&str>,
    ) -> Result<(), RuntimeError> {
        // A method's home object resolves `super.x`: instance methods and
        // accessors use the prototype; static members use the constructor.
        let home_object = if method.is_static {
            Value::function(constructor_function.clone())
        } else {
            Value::object(prototype.clone())
        };
        let class_upvalue = self.class_inner_upvalue(constructor_function, name);
        let method_function = Function::new_user_compiled(CompiledUserFunction {
            name: class_method_function_name(method, &key),
            has_name_binding: false,
            params: std::rc::Rc::new(method.params.clone()),
            creation: self.current_creation_context(),
            bytecode: method.bytecode.clone(),
            source_text: method.source_text.clone(),
            local_names: method.local_names.clone().into(),
            constructable: false,
            is_strict: true,
            lexical_this: false,
            lexical_arguments: false,
            lexical_call: None,
            is_generator: method.is_generator,
            is_async: method.is_async,
            is_class_constructor: false,
            is_derived_constructor: false,
            owner_kind: crate::context::OwnerKind::Function,
            home_object: Some(home_object.clone()),
            super_constructor: None,
            lexical_scope: self.closure_scope_cursor(&method.bytecode),
            upvalues: self.captured_upvalues_for_function_with_override(
                &method.bytecode,
                &method.lexical_captures,
                name.zip(class_upvalue.as_ref()),
            ),
        });
        if method.is_generator && method.is_async {
            crate::async_generator::wire_async_generator_function_intrinsics(
                &method_function,
                &self.context(),
            );
        } else if method.is_generator {
            self.wire_generator_function_intrinsics(&method_function);
        } else if method.is_async {
            self.wire_async_function_intrinsics(&method_function);
        }
        let function_value = Value::function(method_function);

        // Static members live on the constructor; instance members on the
        // prototype.
        let target = home_object;

        let descriptor = match method.method_kind {
            // Methods are non-enumerable, writable, configurable.
            ClassMethodKind::Method => Property::data(function_value, false, true, true),
            // Accessors are non-enumerable, configurable; merge with an
            // existing accessor for the same key.
            ClassMethodKind::Getter => merge_accessor(
                &target,
                &key,
                Property::accessor(Some(function_value), None, false, true),
            ),
            ClassMethodKind::Setter => merge_accessor(
                &target,
                &key,
                Property::accessor(None, Some(function_value), false, true),
            ),
        };

        // Member definition only needs realm access (array length coercion on
        // concrete values); no frame bindings can change here.
        let success = self.with_context(|prop_env| {
            object::define_property_on_value_key(target, key, descriptor, prop_env)
        })?;
        if !success {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot define class member".to_owned(),
            });
        }
        Ok(())
    }

    /// Builds the initializer thunk function for a field. The thunk runs with
    /// `this` bound at call time; its home object resolves `super.x` (instance
    /// fields use the prototype, static fields the constructor).
    pub(super) fn build_field_initializer(
        &mut self,
        field: &ClassFieldDef,
        prototype: &ObjectRef,
        constructor_function: &Function,
        name: Option<&str>,
    ) -> Option<Function> {
        let ClassFieldInitializerDef {
            local_names,
            lexical_captures,
            bytecode,
        } = field.initializer.as_ref()?;
        let home_object = if field.is_static {
            Value::function(constructor_function.clone())
        } else {
            Value::object(prototype.clone())
        };
        let class_upvalue = self.class_inner_upvalue(constructor_function, name);
        Some(Function::new_user_compiled(CompiledUserFunction {
            name: None,
            has_name_binding: false,
            params: std::rc::Rc::new(qjs_ast::FunctionParams::positional(Vec::new())),
            creation: self.current_creation_context(),
            bytecode: bytecode.clone(),
            source_text: None,
            local_names: local_names.clone().into(),
            constructable: false,
            is_strict: true,
            lexical_this: false,
            lexical_arguments: false,
            lexical_call: None,
            is_generator: false,
            is_async: false,
            is_class_constructor: false,
            is_derived_constructor: false,
            owner_kind: crate::context::OwnerKind::Field,
            home_object: Some(home_object),
            super_constructor: None,
            lexical_scope: self.closure_scope_cursor(bytecode),
            upvalues: self.captured_upvalues_for_function_with_override(
                bytecode,
                lexical_captures,
                name.zip(class_upvalue.as_ref()),
            ),
        }))
    }

    /// Runs a `static { ... }` block at class definition: builds a parameterless
    /// strict thunk whose home object and `this` are the constructor (so
    /// `super.x` resolves against the constructor's [[Prototype]]) and calls it.
    pub(super) fn run_static_block(
        &mut self,
        block: &ClassStaticBlockDef,
        constructor_function: &Function,
        name: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let ClassStaticBlockDef {
            local_names,
            lexical_captures,
            bytecode,
        } = block;
        let class_upvalue = self.class_inner_upvalue(constructor_function, name);
        let thunk = Function::new_user_compiled(CompiledUserFunction {
            name: None,
            has_name_binding: false,
            params: std::rc::Rc::new(qjs_ast::FunctionParams::positional(Vec::new())),
            creation: self.current_creation_context(),
            bytecode: bytecode.clone(),
            source_text: None,
            local_names: local_names.clone().into(),
            constructable: false,
            is_strict: true,
            lexical_this: false,
            lexical_arguments: false,
            lexical_call: None,
            is_generator: false,
            is_async: false,
            is_class_constructor: false,
            is_derived_constructor: false,
            owner_kind: crate::context::OwnerKind::StaticBlock,
            home_object: Some(Value::function(constructor_function.clone())),
            super_constructor: None,
            lexical_scope: self.closure_scope_cursor(bytecode),
            upvalues: self.captured_upvalues_for_function_with_override(
                bytecode,
                lexical_captures,
                name.zip(class_upvalue.as_ref()),
            ),
        });
        self.run_field_initializer(&thunk, Value::function(constructor_function.clone()))?;
        Ok(())
    }

    /// Runs a field initializer thunk with the given `this` value and returns
    /// its result.
    pub(super) fn run_field_initializer(
        &mut self,
        thunk: &Function,
        this_value: Value,
    ) -> Result<Value, RuntimeError> {
        self.with_context(|env| call_field_initializer(thunk, this_value, env))
    }

    /// Reads `super.<name>`: the property is looked up on the [[Prototype]] of
    /// the current method's home object with the current `this` as the
    /// receiver, so inherited accessors run with the right `this`. The site
    /// caches by the layout of that prototype; which object it is comes from
    /// the home object every time. The value goes to `dst`, or for a method to
    /// `dst + 1` with the receiver in `dst`, ready for `CallResolved`.
    pub(super) fn super_named_get(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
        method: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let operands = self.super_reference();
        let Some((receiver, lookup_base)) = self.handle_runtime_result(operands)? else {
            return Ok(None);
        };
        let dst = if method {
            self.write_reg(dst, receiver.clone());
            dst + 1
        } else {
            dst
        };
        let read = self.super_named_read(code, lookup_base, receiver, site);
        let Some(read) = self.handle_runtime_result(read)? else {
            return Ok(None);
        };
        self.settle_property_read(dst, read, false)
    }

    fn super_named_read(
        &mut self,
        code: &Bytecode,
        lookup_base: Value,
        receiver: Value,
        site: &NamedGetSite,
    ) -> Result<PropertyRead, RuntimeError> {
        if let Some(value) = lookup_base.unconditional_named_js_hook(&site.js_key) {
            return Ok(PropertyRead::Value(value));
        }
        if let Some(value) = site.cache.get_value(&lookup_base, None) {
            return Ok(PropertyRead::Value(value));
        }
        if let Some(property) = site.cache.hot_mono_accessor(&lookup_base) {
            return self.read_accessor(property, receiver);
        }
        let name = code.linked_property_name(self.realm().atoms(), site.name)?;
        let domain = Some(self.realm().atoms());
        match site
            .cache
            .read_outcome_after_data_miss(&lookup_base, &name, domain)
        {
            Some(ReadOutcome::Value(value)) => Ok(PropertyRead::Value(value)),
            Some(ReadOutcome::Accessor(property)) => self.read_accessor(property, receiver),
            None => self
                .super_get_from(
                    lookup_base,
                    receiver,
                    &PropertyKey::String(site.js_key.clone()),
                )
                .map(PropertyRead::Value),
        }
    }

    pub(super) fn super_get_from(
        &mut self,
        lookup_base: Value,
        receiver: Value,
        key: &PropertyKey,
    ) -> Result<Value, RuntimeError> {
        // GetSuperBase yields the home object's [[Prototype]]; reading a property
        // off it requires RequireObjectCoercible, so a `null` super base (e.g.
        // `extends null` or a null-proto home object) throws a TypeError.
        if lookup_base.is_nullish() {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot read property of null or undefined super base"
                    .to_owned(),
            });
        }
        let value = self.with_context(|env| {
            property_value_key_with_receiver(lookup_base, key, receiver, env)
        })?;
        Ok(value)
    }

    /// Resolves `super.<key> = value`: the write targets the current method's
    /// home object [[Prototype]] and uses current `this` as the receiver.
    pub(super) fn super_set(
        &mut self,
        val_reg: u16,
        key: &PropertyKey,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        let value = self.take_reg(val_reg);
        self.super_set_value(key.clone(), value, is_strict)
    }

    pub(super) fn super_set_value(
        &mut self,
        key: PropertyKey,
        value: Value,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        let receiver = self.current_this()?;
        let lookup_base = self.super_lookup_base()?;
        self.super_set_value_from(lookup_base, receiver, key, value, is_strict)
    }

    pub(super) fn super_set_value_from(
        &mut self,
        lookup_base: Value,
        receiver: Value,
        key: PropertyKey,
        value: Value,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        if lookup_base.is_nullish() {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot set property on null or undefined super base"
                    .to_owned(),
            });
        }
        let wrote = self.with_context(|env| {
            crate::reflect::ordinary_set(lookup_base, &key, value.clone(), receiver, env)
        })?;
        if !wrote && is_strict {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot set property".to_owned(),
            });
        }
        Ok(value)
    }

    /// Resolves `super[key]` as a method call target, writing `[this, callee]`
    /// to `dst` and `dst + 1` for a following `CallResolved`.
    pub(super) fn super_method_from(
        &mut self,
        dst: u16,
        lookup_base: Value,
        receiver: Value,
        key: PropertyKey,
    ) -> Result<(), RuntimeError> {
        let callee = self.super_get_from(lookup_base, receiver.clone(), &key)?;
        self.write_reg(dst, receiver);
        self.write_reg(dst + 1, callee);
        Ok(())
    }

    pub(super) fn super_reference(&mut self) -> Result<(Value, Value), RuntimeError> {
        let receiver = self.current_this()?;
        let lookup_base = self.super_lookup_base()?;
        Ok((receiver, lookup_base))
    }

    pub(super) fn super_call(
        &mut self,
        dst: u16,
        arguments: Vec<Value>,
    ) -> Result<(), RuntimeError> {
        let result = self.super_call_inner(arguments);
        if let Some(this_value) = self.handle_runtime_result(result)? {
            if let Some(cell) = self.derived_this_cell() {
                cell.initialize(this_value.clone())?;
            }
            let field_result = self.initialize_derived_instance_fields(&this_value);
            if self.handle_runtime_result(field_result)?.is_none() {
                return Ok(());
            }
            self.write_reg(dst, this_value);
        }
        Ok(())
    }

    /// Runs the active derived constructor's instance-field initializers once
    /// `super(...)` has bound `this`.
    fn initialize_derived_instance_fields(
        &mut self,
        this_value: &Value,
    ) -> Result<Value, RuntimeError> {
        let Some(crate::ValueOwned::Function(constructor)) = self
            .env_mut()
            .active_constructor()
            .map(crate::Value::into_owned)
        else {
            return Ok(Value::undefined());
        };
        let result = self.with_context(|env| {
            crate::function::initialize_instance_fields(&constructor, this_value, env)
        });
        result.map(|()| Value::undefined())
    }

    fn super_call_inner(&mut self, arguments: Vec<Value>) -> Result<Value, RuntimeError> {
        let super_constructor = self.current_super_constructor()?;
        let Some(super_constructor) = super_constructor else {
            return Err(RuntimeError {
                thrown: None,
                message: "SyntaxError: 'super' keyword unexpected here".to_owned(),
            });
        };
        let new_target = self
            .env_mut()
            .lexical_new_target()
            .unwrap_or_else(|| super_constructor.clone());

        let result = self
            .with_context(|env| construct_function(super_constructor, new_target, arguments, env));
        let value = result?;
        // A repeated `super(...)` still performs the parent construction after
        // argument evaluation, then fails while trying to initialize `this`.
        let this_is_bound = self.derived_this_cell().map_or_else(
            || self.env_mut().owner_kind().is_some(),
            |cell| cell.is_initialized(),
        );
        if this_is_bound {
            return Err(RuntimeError {
                thrown: None,
                message: "ReferenceError: super constructor may only be called once".to_owned(),
            });
        }
        Ok(value)
    }

    fn current_super_constructor(&mut self) -> Result<Option<Value>, RuntimeError> {
        if let Some(active_constructor) = self.env_mut().active_constructor()
            && let Some(prototype) = value_prototype_slot(active_constructor, &self.context())
        {
            return Ok(Some(prototype.to_value()));
        }
        Ok(self.env_mut().super_constructor())
    }

    fn current_this(&mut self) -> Result<Value, RuntimeError> {
        self.this_value()
    }

    /// Returns the lookup base for `super` property access: the [[Prototype]]
    /// of the current method's home object.
    fn super_lookup_base(&mut self) -> Result<Value, RuntimeError> {
        let Some(home) = self.home_object() else {
            return Err(RuntimeError {
                thrown: None,
                message: "SyntaxError: 'super' keyword unexpected here".to_owned(),
            });
        };
        match value_prototype_slot(home, &self.context()) {
            Some(prototype) => Ok(prototype.to_value()),
            None => Ok(Value::undefined()),
        }
    }

    /// Wires a freshly created generator function into the generator intrinsic
    /// chain: its [[Prototype]] becomes `%GeneratorFunction.prototype%`, and its
    /// own `prototype` property's [[Prototype]] becomes `%GeneratorPrototype%`
    /// so generator instances inherit `next`/`return`/`throw`.
    pub(super) fn wire_generator_function_intrinsics(&mut self, function: &Function) {
        crate::generator::wire_generator_function_intrinsics(function, &self.context());
    }

    /// Wires a freshly created async function into the async intrinsic chain:
    /// its `[[Prototype]]` becomes `%AsyncFunction.prototype%`. Async functions
    /// are non-constructable and carry no own `prototype` property.
    pub(super) fn wire_async_function_intrinsics(&mut self, function: &Function) {
        crate::async_function::wire_async_function_intrinsics(function, &self.context());
    }
}

/// The resolved heritage of a class with an `extends` clause.
pub(super) enum ClassHeritage {
    /// `extends null`: the prototype object has a null [[Prototype]].
    Null,
    /// `extends <constructor>`: the parent constructor and its `prototype`.
    Parent(Box<ClassHeritageParent>),
}

pub(super) struct ClassHeritageParent {
    pub(super) constructor: Value,
    pub(super) prototype: Option<crate::Prototype>,
}

pub(super) fn function_prototype_value(env: &crate::context::Context<'_>) -> Option<Value> {
    env.realm().function_prototype().map(|p| p.to_value())
}

impl ClassHeritage {
    pub(super) fn resolve(
        value: Value,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Self, RuntimeError> {
        match value.into_owned() {
            crate::ValueOwned::Null => Ok(Self::Null),
            crate::ValueOwned::Function(function) if function.constructable => {
                let constructor = Value::function(function);
                let prototype = class_heritage_prototype_slot(
                    property_value(constructor.clone(), "prototype", env)?,
                    env,
                )?;
                Ok(Self::Parent(Box::new(ClassHeritageParent {
                    constructor,
                    prototype,
                })))
            }
            _ => Err(RuntimeError {
                thrown: None,
                message: "TypeError: class heritage must be a constructor or null".to_owned(),
            }),
        }
    }
}

fn class_heritage_prototype_slot(
    value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Null => Ok(None),
        crate::ValueOwned::Object(prototype) if crate::symbol::is_symbol_primitive(&prototype) => {
            Err(class_heritage_prototype_error())
        }
        crate::ValueOwned::Object(prototype) => Ok(Some(crate::Prototype::Object(prototype))),
        crate::ValueOwned::Function(prototype) => Ok(Some(crate::Prototype::Function(prototype))),
        crate::ValueOwned::Array(array) => Ok(Some(array_as_prototype_slot(&array, env))),
        _ => Err(class_heritage_prototype_error()),
    }
}

fn class_heritage_prototype_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: superclass prototype must be an object or null".to_owned(),
    }
}

pub(super) fn class_method_function_name(
    method: &ClassMethodDef,
    key: &PropertyKey,
) -> Option<JsString> {
    let base_name = method
        .name
        .clone()
        .or_else(|| function_name_from_property_key(key));
    class_method_function_name_with_base(method.method_kind, base_name)
}

pub(super) fn class_method_function_name_with_base(
    kind: ClassMethodKind,
    base_name: Option<JsString>,
) -> Option<JsString> {
    match kind {
        ClassMethodKind::Method => base_name,
        ClassMethodKind::Getter => {
            let base = base_name.unwrap_or_default();
            let mut out = JsStringBuilder::with_capacity(4 + base.len_units());
            out.push_str("get ");
            out.push_js_string(&base);
            Some(out.finish())
        }
        ClassMethodKind::Setter => {
            let base = base_name.unwrap_or_default();
            let mut out = JsStringBuilder::with_capacity(4 + base.len_units());
            out.push_str("set ");
            out.push_js_string(&base);
            Some(out.finish())
        }
    }
}

pub(super) fn function_name_from_property_key(key: &PropertyKey) -> Option<JsString> {
    match key {
        PropertyKey::Index(idx) => Some(PropertyKey::index_to_js_string(*idx)),
        PropertyKey::String(name) => Some(name.clone()),
        PropertyKey::Symbol(symbol) => {
            let name = symbol_function_name_description(symbol)
                .map(|description| {
                    let mut out = JsStringBuilder::with_capacity(2 + description.len_units());
                    out.push_unit(u16::from(b'['));
                    out.push_js_string(&description);
                    out.push_unit(u16::from(b']'));
                    out.finish()
                })
                .unwrap_or_default();
            Some(name)
        }
    }
}

/// Installs a field value on a target via CreateDataPropertyOrThrow semantics:
/// an enumerable, writable, configurable own data property.
pub(crate) fn install_field_value(
    target: &Value,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let descriptor = Property::data(value, true, true, true);
    let success = object::define_property_on_value_key(target.clone(), key, descriptor, env)?;
    if !success {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot define class field".to_owned(),
        });
    }
    Ok(())
}

/// Merges a new accessor descriptor with any existing accessor for the same
/// key on `target`, so a `get`/`set` pair declared separately combines into a
/// single accessor property.
fn merge_accessor(target: &Value, key: &PropertyKey, mut descriptor: Property) -> Property {
    if let Some(existing) = own_property_for_key(target, key)
        && existing.is_accessor()
    {
        descriptor.merge_missing_accessor_halves(existing);
    }
    descriptor
}

fn own_property_for_key(target: &Value, key: &PropertyKey) -> Option<Property> {
    match (target.view(), key) {
        (crate::ValueView::Function(function), PropertyKey::Index(idx)) => {
            function.own_index_property(*idx)
        }
        (crate::ValueView::Function(function), PropertyKey::String(key)) => {
            function_own_js_property_descriptor(function, key)
        }
        (crate::ValueView::Function(function), PropertyKey::Symbol(symbol)) => {
            function.own_symbol_property(symbol)
        }
        (crate::ValueView::Object(object), PropertyKey::Index(idx)) => {
            object.own_index_property(*idx)
        }
        (crate::ValueView::Object(object), PropertyKey::String(key)) => object.own_property_js(key),
        (crate::ValueView::Object(object), PropertyKey::Symbol(symbol)) => {
            object.own_symbol_property(symbol)
        }
        _ => None,
    }
}
