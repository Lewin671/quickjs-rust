//! Immutable creation metadata shared by roots, functions and retained jobs.
//! Module routes point to canonical cells. No execution binding values or
//! activation-local names are captured here.
use super::Realm;
use crate::{function::DynamicBindings, module::ModuleHostRef, private::PrivateEnvironment};
use std::rc::Rc;
/// Structurally immutable module-import routing shared by function objects and
/// call frames. Module setup uses copy-on-write so environment clones preserve
/// their previous routing table while ordinary scripts and nested functions
/// retain only one pointer-sized empty map.
pub(crate) type ModuleImports = Rc<ModuleImportMap>;
pub(crate) type ModuleImportMap =
    crate::value::name_hash::NameMap<String, (DynamicBindings, String)>;

#[derive(Clone)]
pub(crate) struct ModuleContext {
    pub(crate) imports: ModuleImports,
    pub(crate) live: Option<DynamicBindings>,
}

impl ModuleContext {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_module_imports(&self.imports);
        if let Some(live) = &self.live {
            visitor.visit_dynamic_bindings(live);
        }
    }
}

#[derive(Clone)]
pub(crate) enum ScriptOrModule {
    Script(Option<ModuleHostRef>),
    Module(Option<ModuleHostRef>),
}
impl ScriptOrModule {
    pub(crate) fn host(&self) -> Option<&ModuleHostRef> {
        match self {
            Self::Script(host) | Self::Module(host) => host.as_ref(),
        }
    }
    pub(crate) fn set_host(&mut self, host: ModuleHostRef) {
        match self {
            Self::Script(selected) | Self::Module(selected) => *selected = Some(host),
        }
    }
    pub(crate) fn select_module(&mut self) {
        *self = Self::Module(self.host().cloned());
    }
}

#[derive(Clone)]
pub(crate) struct CreationContext {
    pub(crate) realm: Realm,
    pub(crate) module: Option<Rc<ModuleContext>>,
    pub(crate) referrer: ScriptOrModule,
    pub(crate) private: Option<PrivateEnvironment>,
    // The existing Function/arguments APIs retain an imports handle even for
    // scripts. Keep one empty metadata handle per root, shared by its views.
    pub(crate) empty_imports: ModuleImports,
}
impl CreationContext {
    pub(crate) fn root(realm: Realm) -> Rc<Self> {
        if let Some(creation) = realm.cached_root_creation() {
            return creation;
        }
        let creation = Rc::new(Self {
            realm,
            module: None,
            referrer: ScriptOrModule::Script(None),
            private: None,
            empty_imports: ModuleImports::default(),
        });
        creation.realm.cache_root_creation(Rc::downgrade(&creation));
        creation
    }
    pub(crate) fn imports(&self) -> &ModuleImports {
        self.module
            .as_ref()
            .map_or(&self.empty_imports, |module| &module.imports)
    }
    pub(crate) fn module_mut(&mut self) -> &mut ModuleContext {
        Rc::make_mut(self.module.get_or_insert_with(|| {
            Rc::new(ModuleContext {
                imports: self.empty_imports.clone(),
                live: None,
            })
        }))
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_realm(&self.realm);
        if let Some(module) = &self.module {
            visitor.visit_module_context(module);
        }
        if let Some(host) = self.referrer.host() {
            visitor.visit_module_host(host);
        }
        if let Some(private) = &self.private {
            visitor.visit_private_environment(private);
        }
        visitor.visit_module_imports(&self.empty_imports);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    #[test]
    fn root_metadata_is_shared_weakly_and_mutation_cannot_change_the_default() {
        let realm = crate::function::new_realm(HashMap::new());
        let first = CreationContext::root(realm.clone());
        let second = CreationContext::root(realm.clone());
        assert!(Rc::ptr_eq(&first, &second));
        drop(second);
        let old = Rc::downgrade(&first);
        let mut selected = first;
        Rc::make_mut(&mut selected).referrer.select_module();
        assert!(old.upgrade().is_none());
        let default = CreationContext::root(realm);
        assert!(matches!(default.referrer, ScriptOrModule::Script(None)));
        assert!(!Rc::ptr_eq(&selected, &default));
        let weak = Rc::downgrade(&default);
        drop(default);
        assert!(weak.upgrade().is_none());
    }
}
