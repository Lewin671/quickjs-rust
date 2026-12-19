//! Public embeddable `Runtime` and `Realm` handles.
//!
//! `Runtime` owns the shared atom table, communicating-realm registry, and
//! register-stack pools. Each `Realm` owns one ECMAScript global environment
//! and its intrinsic prototypes, supporting persistent multi-script and module
//! evaluation without leaking Test262 harness hooks into production realms.
//!
//! ## Teardown contract
//!
//! `Runtime` and all `Realm` handles derived from it share one
//! `Rc<RefCell<RuntimeServices>>` counted by `RuntimeGroup::live_services`.
//!
//! - While any embedder handle (`Runtime`, `Realm`, `HostRoot`, or
//!   `EvalOutcome`) is alive (`live_services > 0`), everything keeps full
//!   ECMAScript semantics. Note that a host callback capturing a `Realm` clone
//!   (such as an interrupt handler or module resolver) keeps `live_services > 0`
//!   and therefore retains the runtime until the callback is cleared or dropped.
//! - Each non-first `Realm` adds `CHILD_REALM_DEBT` (`4_096` in `gc.rs`) to
//!   allocation debt, so `$262.createRealm`-heavy runs trigger automatic
//!   collection against the live-proportional debt threshold at quiescent
//!   turn/job/realm-creation boundaries, in addition to explicit
//!   `Runtime::collect_garbage` and runtime drop.
//! - When the last embedder handle drops (`live_services == 0`),
//!   `RuntimeServices::drop` invokes `RuntimeGroup::teardown_when_orphaned`:
//!   each realm's global environment is torn down (emptying the global object's
//!   own properties while preserving its prototype chain, clearing global
//!   declarative/lexical bindings and realm-owned runtime caches), queued
//!   promise jobs and `kept_alive` are cleared, dead-domain IC/shape/template
//!   caches are detached from bound `Bytecode`s, `ModuleGraph` cached
//!   namespaces are demoted to weak handles (preserving namespace identity on
//!   cross-runtime calls), and orphan cycle collection runs (`gc.rs`).
//! - Host-held `Value`s outliving the `Runtime` remain memory-safe, keep their
//!   own data and prototype chain, and may still be called: syntax and realm
//!   intrinsics keep working, except that explicit global identifier references
//!   throw `ReferenceError`, and `globalThis` as an identifier is gone, so
//!   `typeof globalThis` is `"undefined"`. Dropping the final acyclic host-held
//!   handle triggers a final orphan sweep from `*Data::drop` (zero overhead on
//!   normal `Value::drop`), reclaiming the remaining subgraph, `RealmState`,
//!   and `AtomDomain`. Cross-runtime references — including a foreign-domain
//!   value mutated into a self-cycle inside another runtime — are swept in
//!   either drop order when the referencing runtime collects or tears down.
//! - **Known limits:**
//!   - Directly host-held values that are self-cyclic without going through a
//!     global (such as `class K { static s = K }` or
//!     `var o = {}; o.self = o; o` retained past `Runtime::drop`) never reach
//!     `*Data::drop` when their host handle drops (closing that would require
//!     `Drop` on the `Rc` value wrappers, which costs the hot path); drop such
//!     self-cyclic values before `Runtime` for deterministic reclamation.
//!   - A `Realm::global_this()` handle held past `Runtime::drop` keeps its
//!     domain alive through `global -> prototype chain -> intrinsics ->
//!     RealmState -> global` (since `RealmState.global_this` is a plain
//!     `Option<ObjectRef>` without `RefCell`); drop `Realm::global_this()`
//!     before `Runtime`.
//!   - A host callback capturing a `Realm` clone (such as an interrupt handler
//!     or module resolver) keeps `live_services > 0` until cleared or dropped.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use qjs_parser::{ParseMode, ParseOptions, parse_with_options};

use crate::{
    ArrayRef, EvalError, GLOBAL_THIS_BINDING, ModuleResolver, ObjectRef, Property, RuntimeError,
    RuntimeOptions, Value,
    bytecode::eval_bytecode_in_realm,
    compile_error_stage,
    context::{
        ActivationContext, Context, CreationContext, ExecutionMode, RuntimeGroup, RuntimeServices,
        new_realm_sharing_atoms,
    },
    initialize_builtins,
    property::atom::AtomDomain,
    stack_policy::StackPolicy,
};

/// An embeddable single-threaded ECMAScript runtime instance.
///
/// Realms created from the same `Runtime` share property-name atoms and can
/// exchange objects across realm boundaries while keeping independent global
/// objects and intrinsic prototypes.
pub struct Runtime {
    atoms: AtomDomain,
    stack_policy: Rc<StackPolicy>,
    // Drop `services` before `main_realm` so `main_realm.realm` releases the
    // final strong `RealmState` handle before `main_realm.services` drops the
    // last `RuntimeServices` and triggers orphan teardown.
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
        Self::with_options(RuntimeOptions::default())
            .expect("default RuntimeOptions must be non-zero")
    }

    /// Creates a fresh runtime configured with explicit stack and call-frame budgets.
    ///
    /// # Errors
    ///
    /// Returns an error string if any budget in `options` is zero.
    pub fn with_options(options: RuntimeOptions) -> Result<Self, String> {
        options.validate()?;
        let atoms = AtomDomain::new();
        let stack_policy = Rc::new(StackPolicy::new(options));
        let _group = RuntimeGroup::with_stack_policy(&atoms, Rc::clone(&stack_policy));
        let (raw_realm, global) = new_uninitialized_realm(&atoms);
        let mut services = RuntimeServices::for_realm(&raw_realm);
        initialize_realm_builtins(&raw_realm, &global, &mut services);
        let services = Rc::new(RefCell::new(services));
        let main_realm = Realm {
            realm: raw_realm,
            services: Rc::clone(&services),
        };
        Ok(Self {
            atoms,
            stack_policy,
            services,
            main_realm,
        })
    }

    /// Installs or clears the host interrupt callback polled on every VM loop
    /// backedge (at most one loop iteration — bounded by the static straight-line
    /// instruction count of the enclosing loop body) and on every JavaScript or
    /// native function call entry. When no handler is installed, loop backedges
    /// perform a single byte test against the idle state. Returning `true`
    /// aborts active execution with an uncatchable `InternalError: interrupted`.
    pub fn set_interrupt_handler(&self, handler: Option<Box<dyn FnMut() -> bool>>) {
        self.stack_policy.set_interrupt_handler(handler);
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
        RuntimeGroup::for_atoms(&self.atoms).collect_for_debt_if_quiescent();
        let (raw_realm, global) = new_uninitialized_realm(&self.atoms);
        {
            let mut services = self.services.borrow_mut();
            initialize_realm_builtins(&raw_realm, &global, &mut services);
        }
        Realm {
            realm: raw_realm,
            services: Rc::clone(&self.services),
        }
    }

    /// Runs a backup trial-deletion cycle collection and weak/ephemeron sweep,
    /// returning the number of cyclic heap nodes reclaimed.
    pub fn collect_garbage(&self) -> usize {
        RuntimeGroup::for_atoms(&self.atoms).collect_garbage_from_host()
    }
}

/// Handle to an ECMAScript realm (global object, declarative global environment,
/// and intrinsic prototypes).
#[derive(Clone)]
pub struct Realm {
    // Drop `realm` before `services` so `RealmState` is unrooted before
    // `RuntimeServices::drop` runs orphan teardown.
    realm: crate::function::Realm,
    services: Rc<RefCell<RuntimeServices>>,
}

impl Realm {
    #[cfg(test)]
    pub(crate) fn inner_realm(&self) -> &crate::function::Realm {
        &self.realm
    }

    /// Returns this realm's `globalThis` object value.
    #[must_use]
    pub fn global_this(&self) -> Value {
        self.realm.global_this().unwrap_or(Value::undefined())
    }

    #[cfg(test)]
    pub(crate) fn eval_bytecode_for_test(
        &self,
        bytecode: &crate::Bytecode,
    ) -> Result<Value, RuntimeError> {
        let mut services = self.services.borrow_mut();
        eval_bytecode_in_realm(bytecode, &self.realm, &mut services, None)
    }

    #[cfg(test)]
    pub(crate) fn raw_realm_for_test(&self) -> &crate::context::Realm {
        &self.realm
    }

    /// Defines an ordinary writable, enumerable, configurable property on
    /// `globalThis` (without creating a non-configurable `var` binding).
    pub fn define_global(&self, name: impl Into<String>, value: Value) {
        let key = name.into();
        self.realm.insert_value(key.clone(), value.clone());
        if let Some(crate::ValueOwned::Object(global)) =
            self.realm.global_this().map(crate::Value::into_owned)
        {
            global.define_property(key, Property::data(value, true, true, true));
        }
    }

    /// Defines a writable, non-enumerable, configurable host global property on
    /// `globalThis`.
    pub fn define_non_enumerable_global(&self, name: impl Into<String>, value: Value) {
        let key = name.into();
        self.realm.insert_value(key.clone(), value.clone());
        if let Some(crate::ValueOwned::Object(global)) =
            self.realm.global_this().map(crate::Value::into_owned)
        {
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
        if let Some(crate::ValueOwned::Object(global)) =
            self.realm.global_this().map(crate::Value::into_owned)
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
        self.define_global("scriptArgs", Value::array(array));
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
        let _host_entry = self.realm.group().stack_policy().enter_host();
        let stack_window = self.realm.group().stack_policy().active_stack_window();
        let script = parse_with_options(
            source,
            ParseOptions {
                mode: ParseMode::Script,
                stack_window,
            },
        )
        .map_err(|error| {
            if error.is_stack_overflow() {
                EvalError::from_runtime(
                    self.realm
                        .group()
                        .stack_policy()
                        .stack_overflow_error_in_realm(&self.realm),
                )
            } else {
                EvalError::parse(error.message)
            }
        })?;
        let mut bytecode =
            crate::bytecode::compile_script_classified_with_stack_window(&script, stack_window)
                .map_err(compile_error_stage)?;
        bytecode.mark_script_lexical_routes();
        let mut services = self.services.borrow_mut();
        let outcome = eval_bytecode_in_realm(&bytecode, &self.realm, &mut services, None)
            .map_err(EvalError::from_runtime);
        drop(services);
        if self.realm.group().stack_policy().js_frames() == 0 {
            self.realm.group().clear_kept_objects();
        }
        outcome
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
        let _host_entry = self.realm.group().stack_policy().enter_host();
        let stack_window = self.realm.group().stack_policy().active_stack_window();
        let script = parse_with_options(
            source,
            ParseOptions {
                mode: ParseMode::Script,
                stack_window,
            },
        )
        .map_err(|error| {
            if error.is_stack_overflow() {
                EvalError::from_runtime(
                    self.realm
                        .group()
                        .stack_policy()
                        .stack_overflow_error_in_realm(&self.realm),
                )
            } else {
                EvalError::parse(error.message)
            }
        })?;
        let mut bytecode =
            crate::bytecode::compile_script_classified_with_stack_window(&script, stack_window)
                .map_err(compile_error_stage)?;
        bytecode.mark_script_lexical_routes();
        let host = crate::module::new_script_module_host(referrer, resolver, self.realm.clone());
        let mut services = self.services.borrow_mut();
        let outcome = eval_bytecode_in_realm(&bytecode, &self.realm, &mut services, Some(host))
            .map_err(EvalError::from_runtime);
        drop(services);
        if self.realm.group().stack_policy().js_frames() == 0 {
            self.realm.group().clear_kept_objects();
        }
        outcome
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
        let _host_entry = self.realm.group().stack_policy().enter_host();
        let outcome = crate::module::eval_module_in_realm(
            self.realm.clone(),
            prelude,
            source,
            specifier,
            resolver,
        );
        if self.realm.group().stack_policy().js_frames() == 0 {
            self.realm.group().clear_kept_objects();
        }
        outcome
    }
}

fn new_uninitialized_realm(atoms: &AtomDomain) -> (crate::function::Realm, Value) {
    let global = Value::object(ObjectRef::new(HashMap::new(), atoms));
    let mut values = HashMap::new();
    values.insert(GLOBAL_THIS_BINDING.into(), global.clone());
    values.insert("undefined".into(), Value::undefined());
    let realm = new_realm_sharing_atoms(values, atoms.clone());
    (realm, global)
}

fn initialize_realm_builtins(
    realm: &crate::function::Realm,
    global: &Value,
    services: &mut RuntimeServices,
) {
    let mut activation =
        ActivationContext::new(CreationContext::root(realm.clone()), ExecutionMode::Script);
    initialize_builtins(
        &mut Context {
            runtime: services,
            activation: (&mut activation).into(),
            native: None,
        },
        global,
    );
}
