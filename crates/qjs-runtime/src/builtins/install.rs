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

/// Batch-installs a table of non-enumerable methods onto an `ObjectRef`.
#[inline(never)]
#[allow(dead_code)]
pub(crate) fn install_object_methods(target: &ObjectRef, methods: &[BuiltinMethod], realm: &Realm) {
    let entries = methods
        .iter()
        .map(|method| {
            let function = Function::new_native_static(
                Some(method.name),
                usize::from(method.length),
                method.native,
                false,
                realm,
            );
            (
                method.name,
                Property::non_enumerable(Value::function(function)),
            )
        })
        .collect();
    target.define_builtin_properties(entries);
}

/// Batch-installs static property descriptors plus dynamic extra properties
/// onto an `ObjectRef` in a single `Layout` build.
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
    for method in methods {
        let function = Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            realm,
        );
        entries.push((
            method.name,
            Property::non_enumerable(Value::function(function)),
        ));
    }
    entries.extend(suffix);
    target.define_builtin_properties(entries);
}

/// Installs a single non-enumerable global binding into both the realm lexical
/// table and `global_this`.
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
