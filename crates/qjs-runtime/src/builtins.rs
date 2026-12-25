pub(crate) mod install;
pub(crate) mod lazy;

use crate::{Value, global, object, symbol};

#[cold]
#[inline(never)]
pub(crate) fn initialize_builtins(env: &mut crate::context::Context<'_>, global_this: &Value) {
    // Tier A (eager): Object, Function, Symbol (well-known symbols +
    // Function.prototype[Symbol.hasInstance]), and core globals
    // (NaN, Infinity, undefined, globalThis).
    let object_prototype = object::install_object(env, global_this);
    if let crate::ValueView::Object(global_object) = global_this.view() {
        let _ = global_object.set_prototype(Some(object_prototype.clone()));
    }
    crate::function::install_function(env, global_this, object_prototype.clone());
    symbol::install_symbol(env, global_this, object_prototype.clone());
    global::install_core_globals(env, global_this);

    // Tier B (lazy): arm deferred realization when `global_this` is this
    // realm's registered global object. Synthetic test realms that pass an
    // external global object fall back to eager installation.
    let can_defer = matches!(
        global_this.view(),
        crate::ValueView::Object(global_object) if env.realm().is_global_object(global_object)
    );
    if can_defer {
        env.realm().arm_lazy_builtins();
    } else {
        lazy::install_all_families(env, global_this, object_prototype);
    }
}
