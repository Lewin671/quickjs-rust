//! Lazy arguments values and mapped indices, with entry-captured intrinsics.
//! Distinct binding cells can share one deferred object factory; no read or
//! mutation of a binding may duplicate that factory or retarget its aliases.
use crate::{
    Function, NativeFunction, Property, Prototype, RuntimeError, Value, object_prototype, symbol,
};

use super::BindingCell;

/// One implicit arguments binding's unmaterialized value. Captures are typed,
/// positional and fixed at entry; materialization cannot execute JavaScript.
pub(crate) struct ArgumentsRecipe {
    creation: std::rc::Rc<crate::context::CreationContext>,
    values: Box<[Value]>,
    mapped: Box<[Option<BindingCell>]>,
    prototype: Option<Prototype>,
    iterator: Option<(crate::ObjectRef, Property)>,
    callee: Value,
    restricted: bool,
}

/// Distinct parameter/body bindings may share the value of the one arguments
/// object. Sharing this factory does not alias their assignable binding cells.
pub(crate) struct LazyArguments {
    recipe: std::cell::RefCell<Option<ArgumentsRecipe>>,
    value: std::cell::OnceCell<Value>,
}
impl std::fmt::Debug for LazyArguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyArguments")
            .field("materialized", &self.value.get().is_some())
            .finish_non_exhaustive()
    }
}
impl LazyArguments {
    pub(crate) fn new(recipe: ArgumentsRecipe) -> Self {
        Self {
            recipe: std::cell::RefCell::new(Some(recipe)),
            value: std::cell::OnceCell::new(),
        }
    }
    pub(crate) fn value(&self) -> Value {
        self.value
            .get_or_init(|| {
                let recipe = self
                    .recipe
                    .borrow_mut()
                    .take()
                    .expect("arguments factory runs once");
                recipe.materialize()
            })
            .clone()
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(recipe) = self.recipe.try_borrow()
            && let Some(recipe) = recipe.as_ref()
        {
            visitor.visit_creation_context(&recipe.creation);
            for value in &recipe.values {
                visitor.visit_value(value);
            }
            for cell in recipe.mapped.iter().flatten() {
                visitor.visit_binding_cell(cell);
            }
            if let Some(proto) = &recipe.prototype {
                visitor.visit_prototype(proto);
            }
            if let Some((sym, prop)) = &recipe.iterator {
                visitor.visit_object(sym);
                visitor.visit_property(prop);
            }
            visitor.visit_value(&recipe.callee);
        }
        if let Some(value) = self.value.get() {
            visitor.visit_value(value);
        }
    }
    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut recipe_slot) = self.recipe.try_borrow_mut()
            && let Some(mut recipe) = recipe_slot.take()
        {
            for value in &mut recipe.values {
                crate::value::teardown::defer_if_last(value, pending);
            }
            crate::value::teardown::defer_if_last(&mut recipe.callee, pending);
        }
    }

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut recipe) = self.recipe.into_inner() {
            for value in &mut recipe.values {
                crate::value::teardown::defer_if_last(value, pending);
            }
            for cell in recipe.mapped.into_vec().into_iter().flatten() {
                cell.release_into(pending);
            }
            if let Some(proto) = recipe.prototype.take() {
                crate::value::teardown::defer_prototype_if_last(proto, pending);
            }
            if let Some((sym, mut prop)) = recipe.iterator.take() {
                crate::value::teardown::defer_object_if_last(sym, pending);
                prop.defer_children(pending);
            }
            crate::value::teardown::defer_if_last(&mut recipe.callee, pending);
        }
        if let Some(mut value) = self.value.into_inner() {
            crate::value::teardown::defer_if_last(&mut value, pending);
        }
    }
}

impl std::fmt::Debug for ArgumentsRecipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArgumentsRecipe")
            .field("argc", &self.values.len())
            .finish_non_exhaustive()
    }
}

impl ArgumentsRecipe {
    pub(crate) fn prepare_mapped(
        inputs: CallInputs<'_>,
        bytecode: &crate::Bytecode,
        mut local_value: impl FnMut(usize) -> Option<Value>,
        cells: &mut [Option<BindingCell>],
    ) -> Box<[Option<BindingCell>]> {
        let function = inputs.function;
        inputs
            .arguments
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let slot = mapped_argument_parameter(function, index)?;
                Some(
                    cells[slot]
                        .get_or_insert_with(|| {
                            BindingCell::with_metadata(
                                bytecode
                                    .binding_meta(slot)
                                    .expect("mapped parameter metadata"),
                                local_value(slot),
                            )
                        })
                        .clone(),
                )
            })
            .collect()
    }

    pub(crate) fn prepare(
        inputs: CallInputs<'_>,
        mapped: Box<[Option<BindingCell>]>,
        env: &crate::context::Context<'_>,
    ) -> Self {
        crate::diagnostics::count!(arguments_recipes);
        let function = inputs.function;
        let restricted = function.is_strict || !function.params.is_simple();
        Self {
            creation: env.creation_context(),
            values: inputs
                .arguments
                .iter()
                .zip(mapped.iter())
                .map(|(value, cell)| {
                    if cell.is_some() {
                        Value::undefined()
                    } else {
                        value.clone()
                    }
                })
                .collect(),
            mapped,
            prototype: object_prototype(env).map(Prototype::Object),
            iterator: symbol::iterator_symbol(env)
                .map(|key| (key, arguments_iterator_property(function, env))),
            callee: if restricted {
                restricted_callee_value(function, env)
            } else {
                Value::function(function.clone())
            },
            restricted,
        }
    }

    pub(crate) fn materialize(self) -> Value {
        crate::diagnostics::count!(arguments_materializations);
        let realm = &self.creation.realm;
        materialize_arguments_object(
            realm,
            self.values.into_vec(),
            self.mapped.into_vec(),
            self.prototype,
            self.iterator,
            self.callee,
            self.restricted,
        )
    }

    /// Materializes a spec-compliant `Arguments` object directly for a
    /// `LAZY_ARGUMENTS` `ExecFrame` without allocating an `ActivationContext`
    /// or intermediate `LazyArguments` / `ArgumentsRecipe` wrapper.
    pub(crate) fn materialize_direct(
        function: &Function,
        values: Vec<Value>,
        mapped: Vec<Option<BindingCell>>,
    ) -> Value {
        crate::diagnostics::count!(arguments_materializations);
        let realm = function.creation_realm();
        let restricted = function.is_strict || !function.params.is_simple();
        let prototype = realm.object_prototype().map(Prototype::Object);
        let iterator = realm
            .well_known_symbol(symbol::ITERATOR_SYMBOL_INDEX)
            .map(|key| {
                let values_fn = realm
                    .array_proto_values()
                    .map(Value::function)
                    .unwrap_or_else(|| {
                        Value::function(Function::new_native(
                            Some("[Symbol.iterator]"),
                            0,
                            NativeFunction::ArrayPrototypeValues,
                            false,
                            realm,
                        ))
                    });
                (key, Property::non_enumerable(values_fn))
            });
        let callee = if restricted {
            realm
                .throw_type_error()
                .map(Value::function)
                .unwrap_or_else(|| {
                    Value::function(Function::new_native(
                        Some("ThrowTypeError"),
                        0,
                        NativeFunction::ThrowTypeError,
                        false,
                        realm,
                    ))
                })
        } else {
            Value::function(function.clone())
        };
        materialize_arguments_object(
            realm, values, mapped, prototype, iterator, callee, restricted,
        )
    }
}

fn materialize_arguments_object(
    realm: &crate::function::Realm,
    values: Vec<Value>,
    mapped: Vec<Option<BindingCell>>,
    prototype: Option<Prototype>,
    iterator: Option<(crate::ObjectRef, Property)>,
    callee: Value,
    restricted: bool,
) -> Value {
    let width = values.len() + 2 + usize::from(iterator.is_some());
    let prediction = realm.predict_arguments_layout(width, prototype.as_ref());
    let mut sequence =
        crate::value::layout::DataSequence::new(prediction, realm.atoms(), prototype);
    sequence.insert_property(
        "length",
        Property::data(Value::number(values.len() as f64), false, true, true),
    );
    for (index, (value, mapped)) in values.into_iter().zip(mapped).enumerate() {
        if let Some(parameter) = mapped {
            sequence.insert_property(
                &index.to_string(),
                mapped_argument_property(realm, parameter, realm.atoms()),
            );
        } else {
            sequence.insert(&index.to_string(), value);
        }
    }
    let callee = if restricted {
        Property::accessor(Some(callee.clone()), Some(callee), false, false)
    } else {
        Property::non_enumerable(callee)
    };
    sequence.insert_property("callee", callee);
    if let Some((key, property)) = iterator {
        sequence.insert_symbol(&key, property);
    }
    let object = crate::value::OrderedDataPropertyBuilder::finish_unobserved(sequence);
    object.set_to_string_tag("Arguments");
    realm.retain_arguments_layout(&object);
    Value::object(object)
}

fn mapped_argument_parameter(function: &Function, index: usize) -> Option<usize> {
    if function.is_strict || !function.params.is_simple() {
        return None;
    }
    function.bytecode.as_ref()?.mapped_argument_slot(index)
}

fn mapped_argument_property(
    realm: &crate::function::Realm,
    parameter: BindingCell,
    domain: &crate::property::atom::AtomDomain,
) -> Property {
    Property::accessor(
        Some(mapped_argument_getter(realm, parameter.clone(), domain)),
        Some(mapped_argument_setter(realm, parameter, domain)),
        true,
        true,
    )
}

fn mapped_argument_getter(
    realm: &crate::function::Realm,
    parameter: BindingCell,
    _domain: &crate::property::atom::AtomDomain,
) -> Value {
    let mut getter = Function::new_native(
        Some("[[MappedArgumentGet]]"),
        0,
        NativeFunction::MappedArgumentGet,
        false,
        realm,
    );
    getter.push_upvalue(parameter);
    Value::function(getter)
}

fn mapped_argument_setter(
    realm: &crate::function::Realm,
    parameter: BindingCell,
    _domain: &crate::property::atom::AtomDomain,
) -> Value {
    let mut setter = Function::new_native(
        Some("[[MappedArgumentSet]]"),
        1,
        NativeFunction::MappedArgumentSet,
        false,
        realm,
    );
    setter.push_upvalue(parameter);
    Value::function(setter)
}

fn restricted_callee_value(function: &Function, env: &crate::context::Context<'_>) -> Value {
    // Reuse the function creation realm's shared %ThrowTypeError% so the strict
    // `callee` poison getter is the same object as `Function.prototype.arguments`/`caller`'s.
    function
        .realm()
        .and_then(|realm| realm.throw_type_error())
        .or_else(|| env.realm().throw_type_error())
        .map(Value::function)
        .unwrap_or_else(|| {
            Value::function(Function::new_native(
                Some("ThrowTypeError"),
                0,
                NativeFunction::ThrowTypeError,
                false,
                env.realm(),
            ))
        })
}

fn arguments_iterator_property(function: &Function, env: &crate::context::Context<'_>) -> Property {
    // Reuse the shared %Array.prototype.values% so `arguments[Symbol.iterator]`
    // has the same identity as `Array.prototype.values`, falling back to a fresh
    // native if the realm intrinsic is somehow absent.
    let values = function
        .realm()
        .and_then(|realm| realm.array_proto_values())
        .or_else(|| env.realm().array_proto_values())
        .map(Value::function)
        .unwrap_or_else(|| {
            Value::function(Function::new_native(
                Some("[Symbol.iterator]"),
                0,
                NativeFunction::ArrayPrototypeValues,
                false,
                env.realm(),
            ))
        });
    Property::non_enumerable(values)
}

pub(crate) fn native_mapped_argument_get(function: &Function) -> Result<Value, RuntimeError> {
    function
        .upvalues
        .first()
        .map_or(Ok(Value::undefined()), BindingCell::read)
}

pub(crate) fn native_mapped_argument_set(
    function: &Function,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    if let Some(parameter) = function.upvalues.first() {
        parameter.assign(
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            false,
        )?;
    }
    Ok(Value::undefined())
}

/// Borrowed raw call inputs. The plan assigns slots; no name/value map exists.
#[derive(Clone, Copy)]
pub(crate) struct CallInputs<'a> {
    pub(crate) function: &'a Function,
    pub(crate) arguments: &'a [Value],
}
