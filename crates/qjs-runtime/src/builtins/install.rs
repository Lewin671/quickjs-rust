//! Table-driven built-in installation helpers shared across intrinsics.
//!
//! Each installer entry point is marked `#[inline(never)]` so startup wiring
//! stays compact in `.text` instead of duplicating descriptor-construction
//! prologues across every `install_*` function, and uses batch `Layout`
//! installation to avoid intermediate shape transitions and `IdIndex` rebuilds.

use crate::function::Realm;
use crate::{Function, NativeFunction, ObjectRef, Property, Value};

/// Compact static descriptor for a non-enumerable, writable, configurable
/// built-in method or global function (`{ W: true, E: false, C: true }`).
#[derive(Clone, Copy)]
pub(crate) struct BuiltinMethod {
    pub(crate) name: &'static str,
    pub(crate) length: u8,
    pub(crate) native: NativeFunction,
}

impl BuiltinMethod {
    pub(crate) const fn new(name: &'static str, length: u8, native: NativeFunction) -> Self {
        Self {
            name,
            length,
            native,
        }
    }
}

/// Compact static descriptor for a configurable non-enumerable getter-only
/// built-in accessor (`{ get: fn, set: undefined, E: false, C: true }`).
#[derive(Clone, Copy)]
pub(crate) struct BuiltinGetter {
    pub(crate) name: &'static str,
    pub(crate) getter_name: &'static str,
    pub(crate) native: NativeFunction,
}

impl BuiltinGetter {
    pub(crate) const fn new(
        name: &'static str,
        getter_name: &'static str,
        native: NativeFunction,
    ) -> Self {
        Self {
            name,
            getter_name,
            native,
        }
    }
}

/// Compact static descriptor for a built-in data property (method or constant).
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum BuiltinPropKind {
    /// Non-enumerable, writable, configurable native function (`Property::non_enumerable`).
    Method { length: u8, native: NativeFunction },
    /// Read-only, non-enumerable, non-configurable numeric constant (e.g. `Math.PI`, `NaN`).
    ReadOnlyNumber(f64),
    /// Read-only, non-enumerable, non-configurable `undefined`.
    ReadOnlyUndefined,
}

#[derive(Clone, Copy)]
pub(crate) struct BuiltinProp {
    pub(crate) name: &'static str,
    pub(crate) kind: BuiltinPropKind,
}

impl BuiltinProp {
    #[allow(dead_code)]
    pub(crate) const fn method(name: &'static str, length: u8, native: NativeFunction) -> Self {
        Self {
            name,
            kind: BuiltinPropKind::Method { length, native },
        }
    }

    pub(crate) const fn read_only_number(name: &'static str, value: f64) -> Self {
        Self {
            name,
            kind: BuiltinPropKind::ReadOnlyNumber(value),
        }
    }

    pub(crate) const fn read_only_undefined(name: &'static str) -> Self {
        Self {
            name,
            kind: BuiltinPropKind::ReadOnlyUndefined,
        }
    }

    fn into_property(self, realm: &Realm) -> Property {
        match self.kind {
            BuiltinPropKind::Method { length, native } => {
                Property::non_enumerable(Value::function(Function::new_native_static(
                    Some(self.name),
                    usize::from(length),
                    native,
                    false,
                    realm,
                )))
            }
            BuiltinPropKind::ReadOnlyNumber(value) => {
                Property::data(Value::number(value), false, false, false)
            }
            BuiltinPropKind::ReadOnlyUndefined => {
                Property::data(Value::undefined(), false, false, false)
            }
        }
    }
}

/// Appends non-enumerable methods from `methods` to a batch property list.
#[cold]
#[inline(never)]
pub(crate) fn append_builtin_methods(
    entries: &mut Vec<(&'static str, Property)>,
    methods: &[BuiltinMethod],
    realm: &Realm,
) {
    for method in methods {
        entries.push((
            method.name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(method.name),
                usize::from(method.length),
                method.native,
                false,
                realm,
            ))),
        ));
    }
}

/// Appends configurable non-enumerable getter accessors to a batch property list.
#[cold]
#[inline(never)]
pub(crate) fn append_builtin_getters(
    entries: &mut Vec<(&'static str, Property)>,
    getters: &[BuiltinGetter],
    realm: &Realm,
) {
    for getter in getters {
        entries.push((
            getter.name,
            Property::accessor(
                Some(Value::function(Function::new_native_static(
                    Some(getter.getter_name),
                    0,
                    getter.native,
                    false,
                    realm,
                ))),
                None,
                false,
                true,
            ),
        ));
    }
}

/// Batch-installs an optional `constructor` link, static getters, static
/// methods, and optional suffix descriptors onto `target` in one `Layout` build.
#[cold]
#[inline(never)]
pub(crate) fn install_prototype_members(
    target: &ObjectRef,
    constructor: Option<&Function>,
    getters: &[BuiltinGetter],
    methods: &[BuiltinMethod],
    suffix: Vec<(&'static str, Property)>,
    realm: &Realm,
) {
    let mut entries = Vec::with_capacity(
        usize::from(constructor.is_some()) + getters.len() + methods.len() + suffix.len(),
    );
    if let Some(ctor) = constructor {
        entries.push((
            "constructor",
            Property::non_enumerable(Value::function(ctor.clone())),
        ));
    }
    append_builtin_getters(&mut entries, getters, realm);
    append_builtin_methods(&mut entries, methods, realm);
    entries.extend(suffix);
    target.define_builtin_properties(entries);
}

/// Installs a standard constructor + prototype intrinsic with `Symbol.toStringTag`,
/// `constructor` + methods on the prototype, realm constructor-prototype
/// registration, and global binding.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn install_standard_constructor(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
    name: &'static str,
    length: usize,
    ctor_native: NativeFunction,
    intrinsic: crate::context::ConstructorIntrinsic,
    methods: &[BuiltinMethod],
) {
    let realm = env.realm();
    let prototype =
        ObjectRef::with_ordered_prototype(Vec::new(), Some(object_prototype), realm.atoms());
    prototype.set_to_string_tag(name);
    crate::symbol::define_well_known_to_string_tag(env, &prototype, name);
    let function = Function::new_native_constructor_with_prototype(
        name,
        length,
        ctor_native,
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
        realm,
    );
    install_prototype_members(&prototype, Some(&function), &[], methods, Vec::new(), realm);
    realm.initialize_constructor_prototype(intrinsic, prototype);
    install_global_binding(env, global_this, name, Value::function(function));
}

/// Batch-installs a table of non-enumerable methods onto an `ObjectRef`.
#[cold]
#[inline(never)]
#[allow(dead_code)]
pub(crate) fn install_object_methods(target: &ObjectRef, methods: &[BuiltinMethod], realm: &Realm) {
    let mut entries = Vec::with_capacity(methods.len());
    append_builtin_methods(&mut entries, methods, realm);
    target.define_builtin_properties(entries);
}

/// Batch-installs static property descriptors plus dynamic extra properties
/// onto an `ObjectRef` in a single `Layout` build.
#[cold]
#[inline(never)]
#[allow(dead_code)]
pub(crate) fn install_object_props(
    target: &ObjectRef,
    props: &[BuiltinProp],
    extra: Vec<(&'static str, Property)>,
    realm: &Realm,
) {
    let mut entries = Vec::with_capacity(props.len() + extra.len());
    for prop in props {
        entries.push((prop.name, prop.into_property(realm)));
    }
    entries.extend(extra);
    target.define_builtin_properties(entries);
}

/// Batch-installs prefix descriptors, a static method table, and suffix
/// descriptors onto a `Function` in one `Layout` build (preserving exact key order).
#[cold]
#[inline(never)]
pub(crate) fn install_function_methods_with_extras(
    target: &Function,
    prefix: Vec<(&'static str, Property)>,
    methods: &[BuiltinMethod],
    suffix: Vec<(&'static str, Property)>,
    realm: &Realm,
) {
    let mut entries = Vec::with_capacity(prefix.len() + methods.len() + suffix.len());
    entries.extend(prefix);
    append_builtin_methods(&mut entries, methods, realm);
    entries.extend(suffix);
    target.define_builtin_properties(entries);
}

/// Installs a single non-enumerable global binding into both the realm lexical
/// table and `global_this`.
#[cold]
#[inline(never)]
pub(crate) fn install_global_binding(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    name: &'static str,
    value: Value,
) {
    env.insert_realm(name.to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable_str(name, value);
    }
}

/// Batch-installs a table of global native functions into both the realm and
/// `global_this` in a single `Layout` build.
#[cold]
#[inline(never)]
pub(crate) fn install_global_functions(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    methods: &[BuiltinMethod],
) {
    let mut props = Vec::with_capacity(methods.len());
    for method in methods {
        let value = Value::function(Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            env.realm(),
        ));
        env.insert_realm(method.name.to_owned(), value.clone());
        props.push((method.name, Property::non_enumerable(value)));
    }
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_builtin_properties(props);
    }
}

/// Batch-installs static global value properties, dynamic extra globals, and a
/// table of global functions into the realm and `global_this` in one `Layout`.
#[cold]
#[inline(never)]
pub(crate) fn install_global_props_and_functions(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    props: &[BuiltinProp],
    extra: Vec<(&'static str, Property)>,
    methods: &[BuiltinMethod],
) {
    let mut entries = Vec::with_capacity(props.len() + extra.len() + methods.len());
    for prop in props {
        let property = prop.into_property(env.realm());
        env.insert_realm(prop.name.to_owned(), property.value.clone());
        entries.push((prop.name, property));
    }
    for (name, property) in extra {
        env.insert_realm(name.to_owned(), property.value.clone());
        entries.push((name, property));
    }
    for method in methods {
        let value = Value::function(Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            env.realm(),
        ));
        env.insert_realm(method.name.to_owned(), value.clone());
        entries.push((method.name, Property::non_enumerable(value)));
    }
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_builtin_properties(entries);
    }
}
