//! Dynamic-import host state threaded through the VM.
//!
//! A [`ModuleHost`] bundles the per-realm module graph, the owned host
//! [`ModuleResolver`], and the active referrer key (the canonical key of the
//! script or module whose code is running). It is shared by `Rc::clone` into
//! every call frame's [`crate::context::ActivationContext`] and into the promise job queue, so a
//! dynamic `import()` reached from any depth — including a `.then` callback run
//! during job draining — can resolve a specifier against the running referrer
//! and reuse the realm's single module graph.
//!
//! The host owns the resolver (rather than borrowing it) because dynamic import
//! can happen at any point during evaluation, long after the top-level
//! `eval_module`/script call that installed the host has returned control to the
//! VM loop.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use crate::{ObjectRef, Value};

use super::link::{LinkError, LinkErrorKind, ModuleGraph};

/// Shared, mutable dynamic-import host state for one realm.
pub(crate) type ModuleHostRef = Rc<RefCell<ModuleHost>>;

/// Per-module `import.meta` slot shared between a [`Module`] record and any
/// [`ModuleHost`] created for that module without retaining a `ModuleHost`
/// cycle on [`ModuleGraph`].
pub(crate) type ImportMetaSlot = Rc<RefCell<Option<ObjectRef>>>;

/// The classification of a dynamic-import failure, mapped onto the right JS
/// error type when the import promise rejects.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ImportErrorKind {
    /// A parse or link (early) failure: a `SyntaxError`.
    Syntax,
    /// A runtime failure raised while evaluating the imported module body; the
    /// message already carries its own error type.
    Runtime,
}

/// A dynamic-import failure: the message plus how it should reject.
pub(crate) struct ImportError {
    pub(crate) kind: ImportErrorKind,
    pub(crate) message: String,
    pub(crate) thrown: Option<Box<Value>>,
}

/// Per-realm dynamic-import host: the shared module graph (which owns the
/// resolver) and the active referrer key.
///
/// The graph lives behind its own `Rc<RefCell<…>>` so the brief borrow taken to
/// load/link/evaluate a dynamically imported module never overlaps the host
/// borrow held while a job runs.
pub(crate) struct ModuleHost {
    graph: Rc<RefCell<ModuleGraph>>,
    referrer: String,
    import_meta: ImportMetaSlot,
}

impl ModuleHost {
    /// Builds a host over the shared module `graph`, running on behalf of
    /// `referrer`.
    pub(super) fn new(
        graph: Rc<RefCell<ModuleGraph>>,
        referrer: String,
        import_meta: ImportMetaSlot,
    ) -> Self {
        Self {
            graph,
            referrer,
            import_meta,
        }
    }

    /// Wraps the host in a shared cell.
    pub(super) fn into_ref(self) -> ModuleHostRef {
        Rc::new(RefCell::new(self))
    }

    /// The shared module graph handle.
    pub(super) fn graph_ref(&self) -> Rc<RefCell<ModuleGraph>> {
        Rc::clone(&self.graph)
    }

    pub(super) fn referrer(&self) -> &str {
        &self.referrer
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_module_graph(&self.graph);
        visitor.visit_import_meta_slot(&self.import_meta);
    }

    /// Returns this module's cached `import.meta` object without re-borrowing
    /// the module graph (which may be mutably borrowed during static evaluation).
    pub(crate) fn import_meta(&mut self, domain: &crate::property::atom::AtomDomain) -> ObjectRef {
        self.import_meta
            .borrow_mut()
            .get_or_insert_with(|| ObjectRef::with_prototype(HashMap::new(), None, domain))
            .clone()
    }

    /// Resolves and evaluates `specifier` against the active referrer, returning
    /// the requested module's namespace object. The graph deduplicates by key,
    /// so importing an already-loaded module yields the same namespace.
    pub(crate) fn import(
        &mut self,
        specifier: &crate::JsString,
        module_type: Option<&str>,
    ) -> Result<Value, ImportError> {
        let referrer = self.referrer.clone();
        let mut graph = self.graph.borrow_mut();
        graph
            .import_dynamic_owned(specifier, module_type, &referrer)
            .map_err(import_error)
    }
}

fn import_error(error: LinkError) -> ImportError {
    ImportError {
        kind: match error.kind {
            LinkErrorKind::Parse | LinkErrorKind::Syntax => ImportErrorKind::Syntax,
            LinkErrorKind::Runtime => ImportErrorKind::Runtime,
        },
        message: error.message,
        thrown: error.thrown,
    }
}
