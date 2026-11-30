//! Public embeddable `Runtime` and `Realm` handles.
//!
//! `Runtime` owns the shared atom table, communicating-realm registry, and
//! register-stack pools. Each `Realm` owns one ECMAScript global environment
//! and its intrinsic prototypes, supporting persistent multi-script and module
//! evaluation without leaking Test262 harness hooks into production realms.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use qjs_parser::parse_script;

use crate::{
    ArrayRef, EvalError, GLOBAL_THIS_BINDING, ModuleResolver, ObjectRef, Property, RuntimeError,
    Value,
    bytecode::{compile_script_classified, eval_bytecode_in_realm},
    compile_error_stage,
    context::{
        ActivationContext, Context, CreationContext, ExecutionMode, RuntimeServices,
        new_realm_sharing_atoms,
    },
    initialize_builtins,
    property::atom::AtomDomain,
};

/// An embeddable single-threaded ECMAScript runtime instance.
///
/// Realms created from the same `Runtime` share property-name atoms and can
/// exchange objects across realm boundaries while keeping independent global
/// objects and intrinsic prototypes.
pub struct Runtime {
    atoms: AtomDomain,
    services: Rc<RefCell<RuntimeServices>>,
    main_realm: Realm,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// Creates a fresh runtime with one initialized default [`Realm`].
    #[must_use]
    pub fn new() -> Self {
        let atoms = AtomDomain::new();
        let raw_realm = build_initialized_realm(&atoms);
        let services = Rc::new(RefCell::new(RuntimeServices::for_realm(&raw_realm)));
        let main_realm = Realm {
            realm: raw_realm,
            services: Rc::clone(&services),
        };
        Self {
            atoms,
            services,
            main_realm,
        }
    }

    /// Returns the runtime's primary [`Realm`].
    #[must_use]
    pub fn main_realm(&self) -> &Realm {
        &self.main_realm
    }

    /// Creates a new, independent [`Realm`] within this runtime that shares the
    /// runtime's atom domain so objects and functions can cross between realms.
    #[must_use]
    pub fn create_realm(&self) -> Realm {
        let raw_realm = build_initialized_realm(&self.atoms);
        Realm {
            realm: raw_realm,
            services: Rc::clone(&self.services),
        }
    }
}

/// Handle to an ECMAScript realm (global object, declarative global environment,
/// and intrinsic prototypes).
#[derive(Clone)]
pub struct Realm {
    realm: crate::function::Realm,
    services: Rc<RefCell<RuntimeServices>>,
}

impl Realm {
    /// Returns this realm's `globalThis` object value.
    #[must_use]
    pub fn global_this(&self) -> Value {
        self.realm.global_this().unwrap_or(Value::Undefined)
    }

    /// Defines an ordinary writable, enumerable, configurable property on
    /// `globalThis` (without creating a non-configurable `var` binding).
    pub fn define_global(&self, name: impl Into<String>, value: Value) {
        let key = name.into();
        self.realm.insert_value(key.clone(), value.clone());
        if let Some(Value::Object(global)) = self.realm.global_this() {
            global.define_property(key, Property::data(value, true, true, true));
        }
    }

    /// Defines a writable, non-enumerable, configurable host global property on
    /// `globalThis`.
    pub fn define_non_enumerable_global(&self, name: impl Into<String>, value: Value) {
        let key = name.into();
        self.realm.insert_value(key.clone(), value.clone());
        if let Some(Value::Object(global)) = self.realm.global_this() {
            global.define_non_enumerable(key, value);
        }
    }

    /// Reads a global binding or own data property on `globalThis`.
    #[must_use]
    pub fn get_global(&self, name: &str) -> Option<Value> {
        if let Some(cell) = self.realm.cell(name)
            && cell.metadata().kind == crate::binding::BindingKind::Lexical
        {
            return cell.read().ok();
        }
        if let Some(Value::Object(global)) = self.realm.global_this()
            && let Some(prop) = global.own_property(name)
            && !prop.is_accessor()
        {
            return Some(prop.value);
        }
        self.realm.get_value(name)
    }

    /// Installs `scriptArgs` as a configurable global Array of UTF-8 strings,
    /// matching QuickJS-NG's CLI host without mutating user source text.
    pub fn set_script_args(&self, args: &[String]) {
        let elements = args
            .iter()
            .map(|arg| Value::string_from_utf8(arg))
            .collect();
        let array = ArrayRef::new(&self.realm, elements);
        self.define_global("scriptArgs", Value::Array(array));
    }

    /// Installs the Test262 `__quickjsRust*` host primitives on this realm.
    ///
    /// Never called on default production realms.
    pub fn install_test262_host(&self) {
        let Some(global_this) = self.realm.global_this() else {
            return;
        };
        let mut services = self.services.borrow_mut();
        let mut activation = ActivationContext::new(
            CreationContext::root(self.realm.clone()),
            ExecutionMode::Script,
        );
        let mut context = Context {
            runtime: &mut services,
            activation: (&mut activation).into(),
            native: None,
        };
        crate::global::install_test262_host(&mut context, &global_this);
    }

    /// Evaluates script-goal source text in this realm, preserving top-level
    /// `var`, `function`, `let`, `const`, and `class` declarations across calls.
    ///
    /// # Errors
    ///
    /// Returns parser, early compiler, or runtime failures.
    pub fn eval(&self, source: &str) -> Result<Value, RuntimeError> {
        self.eval_classified(source).map_err(|error| RuntimeError {
            thrown: error.thrown,
            message: error.message,
        })
    }

    /// Evaluates script-goal source text in this realm and preserves its
    /// failure stage and error constructor name.
    ///
    /// # Errors
    ///
    /// Returns [`EvalError`] on parse, early, or runtime failure.
    pub fn eval_classified(&self, source: &str) -> Result<Value, EvalError> {
        let script = parse_script(source).map_err(|error| EvalError::parse(error.message))?;
        let mut bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
        bytecode.mark_script_lexical_routes();
        let mut services = self.services.borrow_mut();
        eval_bytecode_in_realm(&bytecode, &self.realm, &mut services, None)
            .map_err(EvalError::from_runtime)
    }

    /// Evaluates script-goal source text in this realm with a dynamic-`import()`
    /// module resolver rooted at `referrer`.
    ///
    /// # Errors
    ///
    /// Returns [`EvalError`] on parse, early, or runtime failure.
    pub fn eval_with_resolver(
        &self,
        source: &str,
        referrer: &str,
        resolver: Box<dyn ModuleResolver>,
    ) -> Result<Value, EvalError> {
        let script = parse_script(source).map_err(|error| EvalError::parse(error.message))?;
        let mut bytecode = compile_script_classified(&script).map_err(compile_error_stage)?;
        bytecode.mark_script_lexical_routes();
        let host = crate::module::new_script_module_host(referrer, resolver, self.realm.clone());
        let mut services = self.services.borrow_mut();
        eval_bytecode_in_realm(&bytecode, &self.realm, &mut services, Some(host))
            .map_err(EvalError::from_runtime)
    }

    /// Evaluates an ECMAScript module (and optional script `prelude`) against
    /// this realm, returning the module namespace object.
    ///
    /// # Errors
    ///
    /// Returns [`EvalError`] on parse, link, or runtime failure.
    pub fn eval_module(
        &self,
        prelude: Option<&str>,
        source: &str,
        specifier: &str,
        resolver: Box<dyn ModuleResolver>,
    ) -> Result<Value, EvalError> {
        crate::module::eval_module_in_realm(
            self.realm.clone(),
            prelude,
            source,
            specifier,
            resolver,
        )
    }
}

fn build_initialized_realm(atoms: &AtomDomain) -> crate::function::Realm {
    let global = Value::Object(ObjectRef::new(HashMap::new(), atoms));
    let mut values = HashMap::new();
    values.insert(GLOBAL_THIS_BINDING.into(), global.clone());
    values.insert("undefined".into(), Value::Undefined);
    let realm = new_realm_sharing_atoms(values, atoms.clone());
    let mut services = RuntimeServices::for_realm(&realm);
    let mut activation =
        ActivationContext::new(CreationContext::root(realm.clone()), ExecutionMode::Script);
    initialize_builtins(
        &mut Context {
            runtime: &mut services,
            activation: (&mut activation).into(),
            native: None,
        },
        &global,
    );
    realm.refresh_dynamic_function_realm_global();
    realm
}
