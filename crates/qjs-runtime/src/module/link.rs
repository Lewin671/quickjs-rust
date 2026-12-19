//! Module graph loading, linking, and evaluation.
//!
//! The graph is keyed by canonical module key. Loading is depth-first and
//! deduplicating; linking resolves every import to an exporting binding (or a
//! namespace object) and reports unresolvable imports / ambiguous star exports
//! as SyntaxErrors; evaluation is a post-order DFS over the dependency graph,
//! mirroring the instantiation/evaluation state machine of ECMAScript 16.2.1.5
//! (`Unlinked` -> `Linking` -> `Linked` -> `Evaluating` -> `Evaluated`).

use std::collections::HashMap;

use crate::{
    JsString, ModuleNamespaceBindings, RuntimeError, Value, bytecode, function::DynamicBindings,
};

use super::namespace::{empty_namespace, populate_namespace};
use super::records::{
    DEFAULT_BINDING, ImportName, LocalExportEntry, ModuleKind, ModuleRecord, ModuleRequest,
    NAMESPACE_BINDING, build_record_with_stack_window,
};
use super::resolver::ModuleResolver;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ResolvedExport {
    Binding {
        module_key: String,
        export_name: JsString,
    },
    Namespace(String),
}

/// A linking-phase failure: a parse error or a SyntaxError-class link error.
#[derive(Clone, Debug)]
pub(super) struct LinkError {
    pub(super) kind: LinkErrorKind,
    pub(super) message: String,
    pub(super) thrown: Option<Box<Value>>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum LinkErrorKind {
    Parse,
    Syntax,
    /// A runtime failure raised while evaluating a module body (used only on the
    /// dynamic-import path, where it rejects the import promise).
    Runtime,
}

impl LinkError {
    fn syntax(message: impl Into<String>) -> Self {
        Self {
            kind: LinkErrorKind::Syntax,
            message: message.into(),
            thrown: None,
        }
    }
}

/// Per-module instantiation/evaluation status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Unlinked,
    Linking,
    Linked,
    Evaluating,
    Evaluated,
}

/// Cached module namespace object handle.
/// Cached module namespace handle on a [`Module`].
///
/// Chooses `Strong` or `Weak` once, at creation, from
/// `RuntimeGroup::live_services()`: strong while the owning `RuntimeGroup` has
/// live embedder handles so `module.[[Namespace]]` obeys ECMA-262 retention
/// semantics, and demoted to `Weak` on orphan teardown (`live_services == 0`)
/// so a host-held namespace returned from `eval_module` is not pinned in a
/// `namespace -> ModuleGraph -> namespace` cycle while still preserving exact
/// namespace identity if a cross-runtime module call resolves the same key
/// while that namespace remains alive.
enum CachedNamespace {
    Strong(crate::ObjectRef),
    Weak(crate::value::ObjectWeakRef),
}

/// A loaded module: its static record, the canonical keys its requested
/// specifiers resolve to, its status, and (once evaluated) its bindings.
struct Module {
    record: ModuleRecord,
    status: Status,
    function_hoists_instantiated: bool,
    /// Resolved canonical key per requested specifier.
    resolved_requests: HashMap<ModuleRequest, String>,
    /// Compiled once before linking creates any namespace or import routes.
    compiled: Option<std::rc::Rc<bytecode::Bytecode>>,
    /// Live lexical binding storage shared with closures created by this
    /// module body. All exports and namespace aliases read these cells.
    live_lexical: DynamicBindings,
    /// Cached namespace object, built lazily.
    namespace: Option<CachedNamespace>,
    /// Shared `import.meta` slot for this module so identity is stable across
    /// calls without retaining a strong `ModuleHost -> ModuleGraph` cycle.
    import_meta: super::host::ImportMetaSlot,
    /// Result promise for a top-level-await body whose dynamic import jobs may
    /// settle after static graph evaluation releases its borrow.
    async_result_promise: Option<crate::ObjectRef>,
    /// Whether this module belongs to the current static module graph
    /// evaluation. Dynamically imported modules reject the `import()` promise;
    /// a caught dynamic-import rejection must not fail the original graph.
    static_evaluation: bool,
}

/// The module graph: a registry of modules keyed by canonical key, plus the
/// single realm shared by every module in the graph.
pub(crate) struct ModuleGraph {
    modules: HashMap<String, Module>,
    realm: bytecode::ModuleRealm,
    /// Root referrer key used to synthesize a dynamic-import host during
    /// top-level-await draining without storing a strong `ModuleHost` cycle.
    root_referrer: Option<String>,
    /// Weak self-handle to this graph so per-module hosts can be built on
    /// demand without creating a `ModuleGraph -> ModuleGraph` strong cycle.
    host_graph: Option<std::rc::Weak<std::cell::RefCell<ModuleGraph>>>,
    /// The owned host resolver, retained for the realm's lifetime so a dynamic
    /// `import()` can resolve specifiers long after the initial load.
    resolver: Option<Box<dyn ModuleResolver>>,
}

impl ModuleGraph {
    pub(super) fn with_realm(realm: bytecode::ModuleRealm) -> Self {
        Self {
            modules: HashMap::new(),
            realm,
            root_referrer: None,
            host_graph: None,
            resolver: None,
        }
    }

    /// Records the dynamic-import host's graph handle and root referrer without
    /// introducing strong self-cycles.
    pub(super) fn set_host(&mut self, host: &super::host::ModuleHostRef) {
        let host = host.borrow();
        self.host_graph = Some(std::rc::Rc::downgrade(&host.graph_ref()));
        self.root_referrer = Some(host.referrer().to_owned());
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_realm(&self.realm);
        for module in self.modules.values() {
            if let Some(compiled) = &module.compiled {
                visitor.visit_bytecode(compiled);
            }
            visitor.visit_dynamic_bindings(&module.live_lexical);
            if let Some(CachedNamespace::Strong(ns)) = &module.namespace {
                visitor.visit_object(ns);
            }
            visitor.visit_import_meta_slot(&module.import_meta);
            if let Some(promise) = &module.async_result_promise {
                visitor.visit_object(promise);
            }
        }
    }

    /// Demotes cached namespace handles to `Weak` during orphan teardown so a
    /// host-held namespace returned from `eval_module` is not pinned in a
    /// `namespace -> ModuleGraph -> namespace` cycle, while preserving exact
    /// namespace identity if a cross-runtime call resolves the same module
    /// while that namespace is still alive.
    pub(crate) fn demote_cached_namespaces(&mut self, pending: &mut Vec<Value>) {
        for module in self.modules.values_mut() {
            if let Some(CachedNamespace::Strong(ns)) = module.namespace.take() {
                let weak = ns.downgrade();
                let mut value = Value::object(ns);
                crate::value::teardown::defer_if_last(&mut value, pending);
                module.namespace = Some(CachedNamespace::Weak(weak));
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&mut self, pending: &mut Vec<Value>) {
        for (_, mut module) in self.modules.drain() {
            module.live_lexical.clear_cycle_edges();
            if let Some(CachedNamespace::Strong(ns)) = module.namespace.take() {
                let mut value = Value::object(ns);
                crate::value::teardown::defer_if_last(&mut value, pending);
            }
            if let Ok(mut meta) = module.import_meta.try_borrow_mut() {
                *meta = None;
            }
        }
        self.resolver = None;
        self.host_graph = None;
    }

    /// Installs the owned host resolver.
    pub(super) fn set_resolver(&mut self, resolver: Box<dyn ModuleResolver>) {
        self.resolver = Some(resolver);
    }

    /// Loads the root module using the graph's own (owned) resolver.
    pub(super) fn load_root(&mut self, specifier: &str, source: &str) -> Result<String, LinkError> {
        let mut resolver = self.resolver.take().expect("resolver installed");
        let result = self.load(specifier, source, resolver.as_mut());
        self.resolver = Some(resolver);
        result
    }

    /// Resolves and evaluates `specifier` against `referrer` using the graph's
    /// own resolver, returning the requested module's namespace object.
    pub(super) fn import_dynamic_owned(
        &mut self,
        specifier: &JsString,
        module_type: Option<&str>,
        referrer: &str,
    ) -> Result<Value, LinkError> {
        let mut resolver = self.resolver.take().expect("resolver installed");
        let result = self.import_dynamic(specifier, module_type, referrer, resolver.as_mut());
        self.resolver = Some(resolver);
        result
    }

    fn check_graph_stack(&self) -> Result<(), RuntimeError> {
        self.realm
            .group()
            .stack_policy()
            .check_call_entry_in_realm(&self.realm)
    }

    fn check_link_stack(&self) -> Result<(), LinkError> {
        self.check_graph_stack().map_err(|error| LinkError {
            kind: LinkErrorKind::Runtime,
            message: error.message,
            thrown: error.thrown,
        })
    }

    fn parse_module_record(&self, source: &str) -> Result<ModuleRecord, LinkError> {
        let stack_window = self.realm.group().stack_policy().active_stack_window();
        build_record_with_stack_window(source, stack_window).map_err(|error| {
            if error.is_stack_overflow() {
                let runtime_err = self
                    .realm
                    .group()
                    .stack_policy()
                    .stack_overflow_error_in_realm(&self.realm);
                LinkError {
                    kind: LinkErrorKind::Runtime,
                    message: runtime_err.message,
                    thrown: runtime_err.thrown,
                }
            } else {
                LinkError {
                    kind: LinkErrorKind::Parse,
                    message: error.message,
                    thrown: None,
                }
            }
        })
    }

    /// Loads, links, and evaluates the module reached by resolving `specifier`
    /// from `referrer`, returning its namespace object. Reuses any module
    /// already present in the graph so the same key yields the same namespace.
    /// This is the dynamic-`import()` entry point.
    pub(super) fn import_dynamic(
        &mut self,
        specifier: &JsString,
        module_type: Option<&str>,
        referrer: &str,
        resolver: &mut dyn ModuleResolver,
    ) -> Result<Value, LinkError> {
        let resolved = resolver.resolve(specifier, referrer).map_err(|error| {
            let display_specifier = specifier.to_utf8_lossy();
            LinkError::syntax(format!(
                "{} (importing '{display_specifier}' from '{referrer}')",
                error.message
            ))
        })?;
        let kind = ModuleKind::from_type(module_type);
        let key = kind.cache_key(&resolved.key);
        if !self.modules.contains_key(&key) {
            match kind {
                ModuleKind::SourceText => {
                    let record = self.parse_module_record(&resolved.source)?;
                    self.insert_and_load_dependencies(key.clone(), record, resolver)?;
                }
                ModuleKind::Bytes => self.insert_bytes_module(key.clone(), resolved.bytes),
                ModuleKind::Json => self.insert_json_module(key.clone(), &resolved.source)?,
                ModuleKind::Text => self.insert_text_module(key.clone(), resolved.source),
            }
        }
        self.link(&key)?;
        self.evaluate_with_drain(&key, false, false)
            .map_err(|error| LinkError {
                // A runtime failure during module evaluation rejects the import
                // promise. Preserve the original JS throw completion when the
                // VM provides one so `throw 'x'` rejects with `'x'`, not a
                // synthesized Error object.
                kind: LinkErrorKind::Runtime,
                message: error.message,
                thrown: error.thrown,
            })?;
        self.settle_started_async_dependencies(true)
            .map_err(|error| LinkError {
                kind: LinkErrorKind::Runtime,
                message: error.message,
                thrown: error.thrown,
            })?;
        Ok(self.namespace(&key))
    }

    /// Evaluates a prelude *script* against the graph's shared realm before any
    /// module body runs, so its top-level bindings (e.g. Test262 harness
    /// includes) are visible to every module in the graph.
    pub(super) fn eval_prelude(&self, source: &str) -> Result<(), RuntimeError> {
        bytecode::eval_prelude_script(source, &self.realm)
    }

    /// Loads the module identified by `(specifier, source)` and, depth-first,
    /// every module it requests, returning the root module's canonical key.
    pub(super) fn load(
        &mut self,
        specifier: &str,
        source: &str,
        resolver: &mut dyn ModuleResolver,
    ) -> Result<String, LinkError> {
        let record = self.parse_module_record(source)?;
        let key = specifier.to_owned();
        self.insert_and_load_dependencies(key.clone(), record, resolver)?;
        Ok(key)
    }

    fn insert_and_load_dependencies(
        &mut self,
        key: String,
        record: ModuleRecord,
        resolver: &mut dyn ModuleResolver,
    ) -> Result<(), LinkError> {
        self.check_link_stack()?;
        if self.modules.contains_key(&key) {
            return Ok(());
        }
        let stack_window = self.realm.group().stack_policy().active_stack_window();
        let compiled = std::rc::Rc::new(
            bytecode::compile_module_with_stack_window(&record.body, stack_window).map_err(
                |error| LinkError {
                    kind: match error.kind {
                        bytecode::CompileErrorKind::StackOverflow => LinkErrorKind::Runtime,
                        bytecode::CompileErrorKind::Parse => LinkErrorKind::Parse,
                        bytecode::CompileErrorKind::Early => LinkErrorKind::Syntax,
                    },
                    message: error.error.message,
                    thrown: error.error.thrown,
                },
            )?,
        );
        let live_lexical = DynamicBindings::new();
        let imports: Vec<_> = record
            .import_entries
            .iter()
            .map(|entry| entry.local_name.clone())
            .collect();
        bytecode::initialize_module_cells(&compiled, &live_lexical, &imports);
        let requested = record.requested_modules.clone();
        self.modules.insert(
            key.clone(),
            Module {
                record,
                status: Status::Unlinked,
                function_hoists_instantiated: false,
                resolved_requests: HashMap::new(),
                compiled: Some(compiled),
                live_lexical,
                namespace: None,
                import_meta: super::host::ImportMetaSlot::default(),
                async_result_promise: None,
                static_evaluation: false,
            },
        );
        for request in requested {
            let resolved = resolver
                .resolve(&request.specifier, &key)
                .map_err(|error| {
                    let display_specifier = request.specifier.to_utf8_lossy();
                    LinkError::syntax(format!(
                        "SyntaxError: {} (importing '{}' from '{key}')",
                        error.message, display_specifier
                    ))
                })?;
            let resolved_key = request.kind.cache_key(&resolved.key);
            self.modules
                .get_mut(&key)
                .expect("module just inserted")
                .resolved_requests
                .insert(request.clone(), resolved_key.clone());
            if self.modules.contains_key(&resolved_key) {
                continue;
            }
            match request.kind {
                ModuleKind::SourceText => {
                    let dep_record = self.parse_module_record(&resolved.source)?;
                    self.insert_and_load_dependencies(resolved_key, dep_record, resolver)?;
                }
                ModuleKind::Bytes => self.insert_bytes_module(resolved_key, resolved.bytes),
                ModuleKind::Json => self.insert_json_module(resolved_key, &resolved.source)?,
                ModuleKind::Text => self.insert_text_module(resolved_key, resolved.source),
            }
        }
        Ok(())
    }

    fn insert_bytes_module(&mut self, key: String, bytes: Vec<u8>) {
        let mut root = crate::context::HostRoot::new(self.realm.clone());
        let value = Value::object(crate::typed_array::create_immutable_uint8_array(
            &bytes,
            &root.context(),
        ));
        let mut exports = HashMap::new();
        exports.insert("default".to_owned(), value);
        self.insert_synthetic_default_module(key, exports);
    }

    fn insert_json_module(&mut self, key: String, source: &str) -> Result<(), LinkError> {
        let mut root = crate::context::HostRoot::new(self.realm.clone());
        let value =
            crate::json::parse_host_json_text(source, &root.context()).map_err(|error| {
                LinkError {
                    kind: LinkErrorKind::Parse,
                    message: error.message,
                    thrown: error.thrown,
                }
            })?;
        let mut exports = HashMap::new();
        exports.insert("default".to_owned(), value);
        self.insert_synthetic_default_module(key, exports);
        Ok(())
    }

    fn insert_text_module(&mut self, key: String, source: String) {
        let mut exports = HashMap::new();
        exports.insert("default".to_owned(), Value::string_from_utf8(&source));
        self.insert_synthetic_default_module(key, exports);
    }

    fn insert_synthetic_default_module(&mut self, key: String, exports: HashMap<String, Value>) {
        let value = exports
            .get("default")
            .cloned()
            .expect("synthetic module has default export");
        let mut live = HashMap::new();
        live.insert(DEFAULT_BINDING.to_owned(), value);
        self.modules.insert(
            key,
            Module {
                record: ModuleRecord {
                    requested_modules: Vec::new(),
                    import_entries: Vec::new(),
                    local_exports: vec![LocalExportEntry {
                        export_name: JsString::from("default"),
                        local_name: DEFAULT_BINDING.to_owned(),
                    }],
                    indirect_exports: Vec::new(),
                    star_exports: Vec::new(),
                    body: qjs_ast::Script {
                        body: Vec::new(),
                        source: String::new().into(),
                        source_is_wtf16: true,
                    },
                },
                status: Status::Evaluated,
                function_hoists_instantiated: true,
                resolved_requests: HashMap::new(),
                compiled: None,
                live_lexical: DynamicBindings::from_values(live),
                namespace: None,
                import_meta: super::host::ImportMetaSlot::default(),
                async_result_promise: None,
                static_evaluation: false,
            },
        );
    }

    /// Links the graph rooted at `key`: validates that every import resolves to
    /// an exporting binding (or namespace) and that no star export is ambiguous.
    pub(super) fn link(&mut self, key: &str) -> Result<(), LinkError> {
        self.check_link_stack()?;
        match self.status(key) {
            Status::Linking | Status::Linked | Status::Evaluating | Status::Evaluated => {
                return Ok(());
            }
            Status::Unlinked => {}
        }
        self.set_status(key, Status::Linking);
        let deps = self.dependency_keys(key);
        for dep in deps {
            self.link(&dep)?;
        }
        // Validate imports resolve to a concrete export or a namespace.
        let imports = self.import_specs(key);
        for (module_request, import_name, local) in imports {
            let target = self.resolved(key, &module_request);
            if let ImportName::Named(name) = &import_name
                && self
                    .resolve_export(&target, name, &mut Vec::new())?
                    .is_none()
            {
                return Err(LinkError::syntax(format!(
                    "SyntaxError: module '{target}' has no export '{name}' \
                     (imported as '{local}' in '{key}')"
                )));
            }
        }
        // ModuleDeclarationInstantiation calls ResolveExport on every exported
        // name; an indirect re-export (`export { x } from './m'`) that resolves
        // to nothing (a re-export cycle) or to two distinct bindings (ambiguous)
        // is a SyntaxError. `resolve_export` already reports the ambiguous case;
        // the cycle case surfaces here as an unresolved (`None`) result.
        let indirect_export_names: Vec<JsString> = self.modules[key]
            .record
            .indirect_exports
            .iter()
            .map(|indirect| indirect.export_name.clone())
            .collect();
        for name in indirect_export_names {
            if self.resolve_export(key, &name, &mut Vec::new())?.is_none() {
                return Err(LinkError::syntax(format!(
                    "SyntaxError: module '{key}' re-export '{name}' could not be resolved"
                )));
            }
        }
        self.set_status(key, Status::Linked);
        Ok(())
    }

    /// Resolves an export name against module `key` per ResolveExport,
    /// following star re-exports. Returns the resolved binding or namespace,
    /// `None` when not found, or a SyntaxError on an ambiguous star resolution.
    fn resolve_export(
        &self,
        key: &str,
        name: &JsString,
        visited: &mut Vec<(String, JsString)>,
    ) -> Result<Option<ResolvedExport>, LinkError> {
        self.check_link_stack()?;
        let probe = (key.to_owned(), name.clone());
        if visited.contains(&probe) {
            // A cycle in star resolution: this path contributes no binding.
            return Ok(None);
        }
        visited.push(probe);
        let module = &self.modules[key];
        for local in &module.record.local_exports {
            if local.export_name == *name {
                // `export {x}` where `x` is itself imported (`import {x} from "m";
                // export {x}`) re-exports the original binding: resolve through
                // the import so a binding re-exported along two `export *` paths
                // compares equal to itself instead of looking ambiguous.
                if let Some(import) = module
                    .record
                    .import_entries
                    .iter()
                    .find(|import| import.local_name == local.local_name)
                {
                    let target = self.resolved(key, &import.module_request);
                    return match &import.import_name {
                        ImportName::Namespace => Ok(Some(ResolvedExport::Namespace(target))),
                        ImportName::Named(inner) => self.resolve_export(&target, inner, visited),
                    };
                }
                return Ok(Some(ResolvedExport::Binding {
                    module_key: key.to_owned(),
                    export_name: name.clone(),
                }));
            }
        }
        for indirect in &module.record.indirect_exports {
            if indirect.export_name == *name {
                let target = self.resolved_source_text(key, &indirect.module_request);
                return match &indirect.import_name {
                    ImportName::Namespace => Ok(Some(ResolvedExport::Namespace(target))),
                    ImportName::Named(inner) => self.resolve_export(&target, inner, visited),
                };
            }
        }
        if name.eq_str("default") {
            return Err(LinkError::syntax(format!(
                "SyntaxError: module '{key}' has no default export"
            )));
        }
        // `export * from` aggregation: a name found in exactly one star target
        // resolves; found in two distinct bindings is ambiguous.
        let mut found: Option<ResolvedExport> = None;
        for star in &module.record.star_exports {
            let target = self.resolved_source_text(key, star);
            if let Some(resolution) = self.resolve_export(&target, name, visited)? {
                match &found {
                    Some(existing) if *existing != resolution => {
                        return Err(LinkError::syntax(format!(
                            "SyntaxError: ambiguous star export '{name}' in module '{key}'"
                        )));
                    }
                    _ => found = Some(resolution),
                }
            }
        }
        Ok(found)
    }

    /// Evaluates the graph rooted at `key` with a post-order DFS over
    /// dependencies, then evaluates `key` itself. `drain` controls whether each
    /// module body drains its promise jobs: the top-level static path drains;
    /// the dynamic-import path defers to the outer job-queue loop so the (then
    /// borrowed) graph is not re-entered mid-evaluation.
    pub(super) fn evaluate(&mut self, key: &str) -> Result<(), RuntimeError> {
        // Defer promise-job draining (including dynamic `import()`) to the
        // top-level loop run with the graph borrow released, so a job can
        // re-borrow the graph without a double-borrow panic.
        self.evaluate_with_drain(key, false, true)
    }

    fn evaluate_with_drain(
        &mut self,
        key: &str,
        drain: bool,
        mark_static: bool,
    ) -> Result<(), RuntimeError> {
        self.check_graph_stack()?;
        if mark_static {
            self.modules
                .get_mut(key)
                .expect("module exists")
                .static_evaluation = true;
        }
        match self.status(key) {
            Status::Evaluating | Status::Evaluated => return Ok(()),
            _ => {}
        }
        self.set_status(key, Status::Evaluating);
        if let Err(error) = self.instantiate_function_hoists(key) {
            self.set_status(key, Status::Linked);
            return Err(error);
        }
        let deps = self.dependency_keys(key);
        let has_deps = !deps.is_empty();
        for dep in deps {
            if let Err(error) = self.evaluate_with_drain(&dep, drain, mark_static) {
                self.set_status(key, Status::Linked);
                return Err(error);
            }
        }
        if has_deps {
            if let Err(error) = self.settle_started_async_dependencies(false) {
                self.set_status(key, Status::Linked);
                return Err(error);
            }
        }
        if let Err(error) = self.evaluate_body(key, drain) {
            self.set_status(key, Status::Linked);
            return Err(error);
        }
        self.set_status(key, Status::Evaluated);
        Ok(())
    }

    fn instantiate_function_hoists(&mut self, key: &str) -> Result<(), RuntimeError> {
        if self.modules[key].function_hoists_instantiated {
            return Ok(());
        }
        let compiled = {
            let module = &self.modules[key];
            bytecode::compile_module_function_hoists(&module.record.body)?
        };
        // Hoists and body attach to the cells created before namespace linking.
        let live_bindings = self.modules[key].live_lexical.clone();
        let live_imports = self.import_live_bindings(key);
        let module_bindings = bytecode::ModuleBindings {
            bindings: live_bindings,
            imports: live_imports,
        };
        let host = self.module_host(key);
        bytecode::eval_module_function_hoists(&compiled, &self.realm, host, module_bindings)?;
        self.modules
            .get_mut(key)
            .expect("module exists")
            .function_hoists_instantiated = true;
        Ok(())
    }

    /// Runs the already compiled body against its canonical module cells.
    fn evaluate_body(&mut self, key: &str, drain: bool) -> Result<(), RuntimeError> {
        let compiled = self.modules[key]
            .compiled
            .clone()
            .expect("source module has code");
        let live_bindings = self.modules[key].live_lexical.clone();
        let live_imports = self.import_live_bindings(key);
        let module_bindings = bytecode::ModuleBindings {
            bindings: live_bindings,
            imports: live_imports,
        };
        let host = self.module_host(key);
        let evaluation =
            bytecode::eval_module_body(&compiled, &self.realm, host, module_bindings, drain)?;
        let module = self.modules.get_mut(key).expect("module exists");
        module.async_result_promise = evaluation.async_result_promise;
        Ok(())
    }

    fn module_host(&self, key: &str) -> Option<super::host::ModuleHostRef> {
        let graph = self.host_graph.as_ref()?.upgrade()?;
        let import_meta = self
            .modules
            .get(key)
            .map(|module| std::rc::Rc::clone(&module.import_meta))
            .unwrap_or_default();
        Some(super::host::ModuleHost::new(graph, key.to_owned(), import_meta).into_ref())
    }

    pub(super) fn async_module_rejection_error_top(&self) -> Option<RuntimeError> {
        self.async_module_rejection_error(false)
    }

    fn async_module_rejection_error(&self, include_dynamic: bool) -> Option<RuntimeError> {
        self.modules
            .values()
            .filter(|module| include_dynamic || module.static_evaluation)
            .filter_map(|module| module.async_result_promise.as_ref())
            .find_map(|promise| match crate::promise::settled_outcome(promise) {
                Some(Err(reason)) => Some(RuntimeError {
                    message: rejection_message(reason.clone()),
                    thrown: Some(Box::new(reason)),
                }),
                _ => None,
            })
    }

    fn settle_started_async_dependencies(&self, include_dynamic: bool) -> Result<(), RuntimeError> {
        let mut root = crate::context::HostRoot::new(self.realm.clone());
        let mut drain_env = root.context();
        if let Some(referrer) = &self.root_referrer
            && let Some(host) = self.module_host(referrer)
        {
            drain_env.set_module_host(host);
        }
        crate::promise::drain_promise_jobs_until_dynamic_import(&mut drain_env)?;
        if let Some(error) = self.async_module_rejection_error(include_dynamic) {
            return Err(error);
        }
        Ok(())
    }

    fn import_live_bindings(&mut self, key: &str) -> Vec<bytecode::ModuleLiveImport> {
        let entries = self.modules[key].record.import_entries.to_vec();
        let mut imports = Vec::new();
        for entry in entries {
            let target = self.resolved(key, &entry.module_request);
            if matches!(entry.import_name, ImportName::Namespace) {
                let mut bindings = HashMap::new();
                bindings.insert(NAMESPACE_BINDING.to_owned(), self.namespace(&target));
                imports.push(bytecode::ModuleLiveImport {
                    local_name: entry.local_name,
                    bindings: DynamicBindings::from_values(bindings),
                    binding_name: NAMESPACE_BINDING.to_owned(),
                });
                continue;
            }
            let ImportName::Named(name) = &entry.import_name else {
                continue;
            };
            let Ok(Some(resolved)) = self.resolve_export(&target, name, &mut Vec::new()) else {
                continue;
            };
            let (module_key, export_name) = match resolved {
                ResolvedExport::Namespace(module_key) => {
                    let bindings = DynamicBindings::new();
                    bindings.insert(NAMESPACE_BINDING.to_owned(), self.namespace(&module_key));
                    imports.push(bytecode::ModuleLiveImport {
                        local_name: entry.local_name,
                        bindings,
                        binding_name: NAMESPACE_BINDING.to_owned(),
                    });
                    continue;
                }
                ResolvedExport::Binding {
                    module_key,
                    export_name,
                } => (module_key, export_name),
            };
            let Some(binding_name) = self.modules[&module_key]
                .record
                .local_exports
                .iter()
                .find(|local| local.export_name == export_name)
                .map(|local| local.local_name.clone())
            else {
                continue;
            };
            imports.push(bytecode::ModuleLiveImport {
                local_name: entry.local_name,
                bindings: self.modules[&module_key].live_lexical.clone(),
                binding_name,
            });
        }
        imports
    }

    /// Reads the value of `name` exported by `key`, following indirect/star
    /// resolution to the binding that actually holds it.
    fn export_value(&mut self, key: &str, name: &JsString) -> Value {
        match self.resolve_export(key, name, &mut Vec::new()) {
            Ok(Some(ResolvedExport::Namespace(module_key))) => self.namespace(&module_key),
            Ok(Some(ResolvedExport::Binding {
                module_key,
                export_name,
            })) => self.live_export_value(&module_key, &export_name),
            _ => Value::undefined(),
        }
    }

    fn live_export_value(&self, key: &str, export_name: &JsString) -> Value {
        let module = &self.modules[key];
        if let Some(local_name) = module
            .record
            .local_exports
            .iter()
            .find(|local| local.export_name == *export_name)
            .map(|local| local.local_name.as_str())
        {
            if let Some(value) = module.live_lexical.get(local_name) {
                return value;
            }
        }
        Value::undefined()
    }

    /// The module namespace object for `key`, built (and cached) lazily from its
    /// resolved export names.
    #[allow(clippy::mutable_key_type)]
    pub(super) fn namespace(&mut self, key: &str) -> Value {
        if let Some(cached) = &self.modules[key].namespace {
            match cached {
                CachedNamespace::Strong(ns) => return Value::object(ns.clone()),
                CachedNamespace::Weak(weak) => {
                    if let Some(ns) = weak.upgrade() {
                        return Value::object(ns);
                    }
                }
            }
        }
        let live_bindings =
            ModuleNamespaceBindings::new(self.modules[key].live_lexical.clone(), HashMap::new());
        let namespace = empty_namespace(live_bindings, self.realm.atoms());
        // CachedNamespace chooses Strong or Weak once, at creation, from
        // `live_services()` (strong while embedder handles exist; weak if
        // created after orphan teardown so it cannot form a new graph cycle).
        let cached = if self.realm.group().live_services() == 0 {
            CachedNamespace::Weak(namespace.downgrade())
        } else {
            CachedNamespace::Strong(namespace.clone())
        };
        self.modules.get_mut(key).expect("module exists").namespace = Some(cached);

        let names = self.export_names(key, &mut Vec::new());
        let mut bindings = Vec::new();
        let mut aliases = HashMap::new();
        for name in names {
            // A namespace omits any name whose resolution is ambiguous.
            if let Some(resolved) = self
                .resolve_export(key, &name, &mut Vec::new())
                .ok()
                .flatten()
            {
                let namespace_name = name.clone();
                let value = self.export_value(key, &name);
                bindings.push((name, value));
                if let ResolvedExport::Binding {
                    module_key,
                    export_name,
                } = resolved
                    && let Some(local_name) = self.modules[&module_key]
                        .record
                        .local_exports
                        .iter()
                        .find(|local| local.export_name == export_name)
                        .map(|local| local.local_name.clone())
                {
                    aliases.insert(
                        namespace_name,
                        (self.modules[&module_key].live_lexical.clone(), local_name),
                    );
                }
            }
        }
        let live_bindings =
            ModuleNamespaceBindings::new(self.modules[key].live_lexical.clone(), aliases);
        namespace.set_module_namespace_bindings(live_bindings);
        populate_namespace(&namespace, &mut bindings, &self.realm);
        Value::object(namespace)
    }

    /// The exported names of `key` (GetExportedNames), including names
    /// contributed by `export * from` targets, excluding `default` from star
    /// aggregation.
    fn export_names(&self, key: &str, visited: &mut Vec<String>) -> Vec<JsString> {
        let mut names = Vec::new();
        let push = |name: &JsString, names: &mut Vec<JsString>| {
            if !names.iter().any(|existing| existing == name) {
                names.push(name.clone());
            }
        };
        let mut stack = vec![(key.to_owned(), true)];
        while let Some((current_key, is_root)) = stack.pop() {
            if visited.contains(&current_key) {
                continue;
            }
            visited.push(current_key.clone());
            let module = &self.modules[&current_key];
            for local in &module.record.local_exports {
                if is_root || !local.export_name.eq_str("default") {
                    push(&local.export_name, &mut names);
                }
            }
            for indirect in &module.record.indirect_exports {
                if is_root || !indirect.export_name.eq_str("default") {
                    push(&indirect.export_name, &mut names);
                }
            }
            for star in module.record.star_exports.iter().rev() {
                let target = self.resolved_source_text(&current_key, star);
                stack.push((target, false));
            }
        }
        names
    }

    // --- small accessors -------------------------------------------------

    fn status(&self, key: &str) -> Status {
        self.modules[key].status
    }

    fn set_status(&mut self, key: &str, status: Status) {
        self.modules.get_mut(key).expect("module exists").status = status;
    }

    fn dependency_keys(&self, key: &str) -> Vec<String> {
        self.modules[key]
            .record
            .requested_modules
            .iter()
            .map(|request| self.resolved(key, request))
            .collect()
    }

    fn resolved(&self, key: &str, request: &ModuleRequest) -> String {
        self.modules[key]
            .resolved_requests
            .get(request)
            .cloned()
            .unwrap_or_else(|| request.kind.cache_key(&request.specifier.to_utf8_lossy()))
    }

    fn resolved_source_text(&self, key: &str, specifier: &JsString) -> String {
        self.resolved(key, &ModuleRequest::source_text(specifier.clone()))
    }

    fn import_specs(&self, key: &str) -> Vec<(ModuleRequest, ImportName, String)> {
        self.modules[key]
            .record
            .import_entries
            .iter()
            .map(|entry| {
                (
                    entry.module_request.clone(),
                    entry.import_name.clone(),
                    entry.local_name.clone(),
                )
            })
            .collect()
    }
}

fn rejection_message(reason: Value) -> String {
    match reason.into_owned() {
        crate::ValueOwned::Object(object) => crate::error::error_object_to_string(&object)
            .unwrap_or_else(|| "module top-level await rejected".to_owned()),
        crate::ValueOwned::String(text) => text.to_string(),
        other => {
            let other = other.into_value();
            format!("{other:?}")
        }
    }
}
