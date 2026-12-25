//! Array, template, and object literal construction for the bytecode VM.

use std::collections::HashMap;
use std::rc::Rc;

use qjs_ast::ObjectPropertyKind;

use crate::{
    ArrayRef, JsString, ObjectRef, Property, PropertyKey, Prototype, RuntimeError, Value,
    array::iterable_values_with_env,
    object, to_property_key_value,
    value::{JsStringBuilder, ObjectLiteralShape},
};

use crate::bytecode::frame_bank::store_slot;
use crate::bytecode::ir::{ArrayElementKind, CachedTemplate, ComputedNameKind, ObjectPropertyMeta};
use crate::bytecode::util::stack_underflow;
use crate::bytecode::vm::Vm;
use crate::bytecode::vm_class::function_name_from_property_key;

/// Fast in-segment dense array literal construction directly over the active
/// frame's register window, including spread elements backed by unmodified
/// built-in `Array`, `Set`, or `String` iterables. Returns `false` if the
/// literal contains elisions or a spread requiring the generic protocol,
/// leaving the registers untouched for the slow handler.
#[inline(never)]
pub(in crate::bytecode) fn try_new_dense_array_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    raw: &crate::bytecode::reg_code::RegInst,
    reg_code: &crate::bytecode::reg_code::RegCode,
) -> bool {
    let dst = raw.a;
    let count = raw.b as usize;
    let elements = &reg_code.arrays[raw.imm as usize];
    if count != elements.len() {
        return false;
    }
    let base = dst as usize;
    if elements
        .iter()
        .all(|element| matches!(element, ArrayElementKind::Expr))
    {
        let mut element_values = Vec::with_capacity(count);
        for index in 0..count {
            element_values.push(std::mem::replace(
                &mut regs[base + index],
                Value::undefined(),
            ));
        }
        let array = ArrayRef::new(realm, element_values);
        store_slot(&mut regs[base], Value::array(array));
        return true;
    }
    try_new_spread_array_in_regs(regs, realm, base, count, elements)
}

#[inline(never)]
fn try_new_spread_array_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    base: usize,
    count: usize,
    elements: &[ArrayElementKind],
) -> bool {
    let mut out = Vec::new();
    for (index, kind) in elements.iter().enumerate() {
        match kind {
            ArrayElementKind::Expr => {
                out.push(crate::bytecode::frame_bank::clone_value_fast(
                    &regs[base + index],
                ));
            }
            ArrayElementKind::Spread => {
                if !crate::bytecode::vm_iter_fast::try_extend_fast_iterable(
                    &regs[base + index],
                    realm,
                    &mut out,
                ) {
                    return false;
                }
            }
            ArrayElementKind::Elision => return false,
        }
    }
    for index in 1..count {
        crate::bytecode::frame_bank::clear_slot(&mut regs[base + index]);
    }
    let array = ArrayRef::new(realm, out);
    store_slot(&mut regs[base], Value::array(array));
    true
}

#[inline(never)]
pub(in crate::bytecode) fn new_const_array_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    dst: u16,
    template: &[Value],
) {
    let array = ArrayRef::new(realm, template.to_vec());
    store_slot(&mut regs[dst as usize], Value::array(array));
}

#[inline(never)]
pub(in crate::bytecode) fn try_new_object_literal_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    dst: u16,
) -> bool {
    let Some(prototype) = realm.object_prototype_ref().cloned() else {
        return false;
    };
    let object = ObjectRef::with_prototype(HashMap::new(), Some(prototype), realm.atoms());
    store_slot(&mut regs[dst as usize], Value::object(object));
    true
}

#[inline(never)]
pub(in crate::bytecode) fn try_new_object_data_literal_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    raw: &crate::bytecode::reg_code::RegInst,
    reg_code: &crate::bytecode::reg_code::RegCode,
) -> bool {
    let Some(prototype) = realm.object_prototype_ref().cloned() else {
        return false;
    };
    let shape = &reg_code.object_shapes[raw.imm as usize];
    build_object_data_literal_in_regs(
        regs,
        realm,
        raw.a,
        raw.b as usize,
        shape.clone(),
        Some(prototype),
    );
    true
}

fn build_object_data_literal_in_regs(
    regs: &mut [Value],
    realm: &crate::function::Realm,
    dst: u16,
    count: usize,
    shape: std::rc::Rc<ObjectLiteralShape>,
    prototype: Option<ObjectRef>,
) {
    let base = dst as usize;
    if count == 2 && shape.unique_len() == 2 {
        let first = std::mem::replace(&mut regs[base], Value::undefined());
        let second = std::mem::replace(&mut regs[base + 1], Value::undefined());
        let home_functions = [&first, &second].map(|value| match value.view() {
            crate::ValueView::Function(function) if !function.constructable => {
                Some(function.clone())
            }
            _ => None,
        });
        let object = ObjectRef::with_literal_pair(shape, [first, second], prototype, realm.atoms());
        for function in home_functions.into_iter().flatten() {
            function.set_home_object(Value::object(object.clone()));
        }
        store_slot(&mut regs[base], Value::object(object));
        return;
    }

    let mut values = Vec::with_capacity(count);
    for index in 0..count {
        values.push(std::mem::replace(
            &mut regs[base + index],
            Value::undefined(),
        ));
    }
    let home_functions = values
        .iter()
        .filter_map(|value| match value.view() {
            crate::ValueView::Function(function) if !function.constructable => {
                Some(function.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let object = ObjectRef::with_literal_properties(shape, values, prototype, realm.atoms());
    for function in home_functions {
        function.set_home_object(Value::object(object.clone()));
    }
    store_slot(&mut regs[base], Value::object(object));
}

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn new_array(
        &mut self,
        dst: u16,
        count: usize,
        elements: &[ArrayElementKind],
    ) -> Result<(), RuntimeError> {
        let base = dst as usize;
        let mut element_values = Vec::with_capacity(count);
        for index in 0..count {
            element_values.push(self.take_reg((base + index) as u16));
        }

        if count == elements.len()
            && elements
                .iter()
                .all(|element| matches!(element, ArrayElementKind::Expr))
        {
            let array = ArrayRef::new(self.realm(), element_values);
            self.write_reg(dst, Value::array(array));
            return Ok(());
        }

        let mut values = Vec::new();
        let mut holes = Vec::new();
        let mut next_value = element_values.into_iter();
        for element in elements {
            match element {
                ArrayElementKind::Expr => {
                    values.push(next_value.next().ok_or_else(stack_underflow)?);
                }
                ArrayElementKind::Elision => {
                    holes.push(values.len());
                    values.push(Value::undefined());
                }
                ArrayElementKind::Spread => {
                    let value = next_value.next().ok_or_else(stack_underflow)?;
                    let result = self
                        .with_context(|env| iterable_values_with_env(value, "array spread", env));
                    match self.handle_runtime_result(result)? {
                        Some(spread_values) => values.extend(spread_values),
                        None => return Ok(()),
                    }
                }
            }
        }
        let array = ArrayRef::new_sparse(self.realm(), values, holes);
        self.write_reg(dst, Value::array(array));
        Ok(())
    }

    pub(in crate::bytecode) fn new_const_array(&mut self, dst: u16, template: &[Value]) {
        let array = ArrayRef::new(self.realm(), template.to_vec());
        self.write_reg(dst, Value::array(array));
    }

    pub(in crate::bytecode) fn extend_array(
        &mut self,
        array_reg: u16,
        count: usize,
        elements: &[ArrayElementKind],
    ) -> Result<(), RuntimeError> {
        let base = array_reg as usize + 1;
        let mut element_values = Vec::with_capacity(count);
        for index in 0..count {
            element_values.push(self.take_reg((base + index) as u16));
        }
        let Some(array) = self.peek_reg(array_reg).clone().into_array() else {
            return Err(stack_underflow());
        };
        let mut next_value = element_values.into_iter();
        for element in elements {
            match element {
                ArrayElementKind::Expr => {
                    array.push_literal_value(next_value.next().ok_or_else(stack_underflow)?);
                }
                ArrayElementKind::Elision => {
                    array.push_literal_hole();
                }
                ArrayElementKind::Spread => {
                    let value = next_value.next().ok_or_else(stack_underflow)?;
                    let result = self
                        .with_context(|env| iterable_values_with_env(value, "array spread", env));
                    match self.handle_runtime_result(result)? {
                        Some(spread_values) => {
                            for spread_value in spread_values {
                                array.push_literal_value(spread_value);
                            }
                        }
                        None => return Ok(()),
                    }
                }
            }
        }
        Ok(())
    }

    pub(in crate::bytecode) fn new_template_object(
        &mut self,
        dst: u16,
        site: usize,
        cooked: &[Option<JsString>],
        raw: &[JsString],
    ) {
        let realm_ptr = Rc::as_ptr(self.realm());
        let cached = self
            .current_bytecode()
            .template_objects
            .borrow()
            .iter()
            .find(|entry| entry.site == site && std::ptr::eq(entry.realm.as_ptr(), realm_ptr))
            .map(|entry| entry.value.clone());
        if let Some(value) = cached {
            self.write_reg(dst, value);
            return;
        }

        let cooked_values = cooked
            .iter()
            .cloned()
            .map(|s| match s {
                Some(s) => Value::string(s),
                None => Value::undefined(),
            })
            .collect::<Vec<_>>();
        let raw_values = raw.iter().cloned().map(Value::string).collect::<Vec<_>>();
        let cooked_array = ArrayRef::new(self.realm(), cooked_values);
        let raw_array = ArrayRef::new(self.realm(), raw_values);
        raw_array.freeze();
        cooked_array.define_property(
            "raw".to_owned(),
            Property::fixed_non_enumerable(Value::array(raw_array)),
        );
        cooked_array.freeze();
        let template_object = Value::array(cooked_array);
        let realm_weak = Rc::downgrade(self.realm());
        self.current_bytecode()
            .template_objects
            .borrow_mut()
            .push(CachedTemplate {
                site,
                realm: realm_weak,
                value: template_object.clone(),
            });
        self.write_reg(dst, template_object);
    }

    pub(in crate::bytecode) fn new_object_literal(&mut self, dst: u16) {
        let prototype = self.cached_object_prototype();
        let object = ObjectRef::with_prototype(HashMap::new(), prototype, self.realm().atoms());
        self.write_reg(dst, Value::object(object));
    }

    pub(in crate::bytecode) fn new_object_data_literal(
        &mut self,
        dst: u16,
        count: usize,
        shape: std::rc::Rc<ObjectLiteralShape>,
    ) -> Result<(), RuntimeError> {
        let prototype = self.cached_object_prototype();
        let realm = self.realm().clone();
        build_object_data_literal_in_regs(self.regs_mut(), &realm, dst, count, shape, prototype);
        Ok(())
    }

    pub(in crate::bytecode) fn set_computed_function_name(
        &mut self,
        key_reg: u16,
        fn_reg: u16,
        kind: ComputedNameKind,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(fn_reg);
        let key_value = self.take_reg(key_reg);
        let key = self.with_context(|key_env| to_property_key_value(key_value, key_env))?;
        if let Some(function) = value.as_function() {
            let base = function_name_from_property_key(&key).unwrap_or_default();
            let name = match kind {
                ComputedNameKind::Plain => base,
                ComputedNameKind::Getter => {
                    let mut out = JsStringBuilder::with_capacity(4 + base.len_units());
                    out.push_str("get ");
                    out.push_js_string(&base);
                    out.finish()
                }
                ComputedNameKind::Setter => {
                    let mut out = JsStringBuilder::with_capacity(4 + base.len_units());
                    out.push_str("set ");
                    out.push_js_string(&base);
                    out.finish()
                }
            };
            function.define_property(
                "name".to_owned(),
                Property::data(Value::string(name), false, false, true),
            );
        }
        self.write_reg(key_reg, key.into_value());
        self.write_reg(fn_reg, value);
        Ok(())
    }

    pub(in crate::bytecode) fn define_object_property(
        &mut self,
        obj_reg: u16,
        key_reg: u16,
        val_reg: u16,
        meta: ObjectPropertyMeta,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(val_reg);
        let key_value = self.take_reg(key_reg);
        let object = self.object_literal_target(obj_reg)?;
        if meta.is_proto_setter {
            apply_object_literal_proto(&object, value, &self.context())?;
            return Ok(());
        }
        if let Some(function) = value.as_function() {
            if !function.constructable {
                function.set_home_object(Value::object(object.clone()));
            }
        }
        let key = self.with_context(|key_env| to_property_key_value(key_value, key_env))?;
        let descriptor = object_property_descriptor(meta.kind, value)?;
        self.with_context(|env| define_object_literal_property(&object, key, descriptor, env))
    }

    pub(in crate::bytecode) fn copy_object_spread(
        &mut self,
        obj_reg: u16,
        src_reg: u16,
    ) -> Result<(), RuntimeError> {
        let source = self.take_reg(src_reg);
        if source.is_nullish() {
            self.object_literal_target(obj_reg)?;
            return Ok(());
        }
        let object = self.object_literal_target(obj_reg)?;
        let result =
            self.with_context(|env| object::enumerable_property_entries_with_symbols(source, env));
        let Some(entries) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        for (key, value) in entries {
            self.with_context(|env| {
                define_object_literal_property(&object, key, Property::enumerable(value), env)
            })?;
        }
        Ok(())
    }

    fn object_literal_target(&self, obj_reg: u16) -> Result<ObjectRef, RuntimeError> {
        match self.peek_reg(obj_reg).view() {
            crate::ValueView::Object(object) => Ok(object.clone()),
            _ => Err(RuntimeError {
                thrown: None,
                message: "object literal target missing".to_owned(),
            }),
        }
    }
}

fn object_property_descriptor(
    kind: ObjectPropertyKind,
    value: Value,
) -> Result<Property, RuntimeError> {
    match kind {
        ObjectPropertyKind::Data => Ok(Property::enumerable(value)),
        ObjectPropertyKind::Getter => Ok(Property::accessor(Some(value), None, true, true)),
        ObjectPropertyKind::Setter => Ok(Property::accessor(None, Some(value), true, true)),
        ObjectPropertyKind::Spread => Err(RuntimeError {
            thrown: None,
            message: "object spread is not a keyed property".to_owned(),
        }),
    }
}

fn apply_object_literal_proto(
    object: &ObjectRef,
    proto: Value,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let prototype = match proto.into_owned() {
        crate::ValueOwned::Null => Some(None),
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => None,
        crate::ValueOwned::Object(object) => Some(Some(Prototype::Object(object))),
        crate::ValueOwned::Function(function) => Some(Some(Prototype::Function(function))),
        crate::ValueOwned::Array(array) => Some(Some(crate::array_as_prototype_slot(&array, env))),
        crate::ValueOwned::Map(map) => Some(Some(Prototype::Object(map.object()))),
        crate::ValueOwned::Set(set) => Some(Some(Prototype::Object(set.object()))),
        _ => None,
    };
    if let Some(prototype) = prototype {
        object
            .set_prototype_slot(prototype)
            .map_err(|()| RuntimeError {
                thrown: None,
                message: "object literal __proto__ assignment failed".to_owned(),
            })?;
    }
    Ok(())
}

fn define_object_literal_property(
    object: &ObjectRef,
    key: PropertyKey,
    mut descriptor: Property,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if descriptor.is_accessor()
        && let Some(existing) = match &key {
            PropertyKey::Index(idx) => object.own_index_property(*idx),
            PropertyKey::String(key) => object.own_property_js(key),
            PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
        }
        && existing.is_accessor()
    {
        descriptor.merge_missing_accessor_halves(existing);
    }
    let success =
        object::define_property_on_value_key(Value::object(object.clone()), key, descriptor, env)?;
    if !success {
        return Err(RuntimeError {
            thrown: None,
            message: "object literal property definition failed".to_owned(),
        });
    }
    Ok(())
}
