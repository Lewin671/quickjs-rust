//! ECMAScript built-in objects, global functions, and lazy realization.
//!
//! - [`install`] provides static `BuiltinMethod`/`BuiltinProp` descriptors and
//!   single-batch `Layout` installation helpers used across builtin families.
//! - [`lazy`] defers realization of Tier-B builtin families behind a single
//!   32-bit pending bitmask on `RealmState` until first global-name or
//!   intrinsic-handle access.
//! - Submodules implement the standard built-in families (`array`, `string`,
//!   `number`, `boolean`, `symbol`, `math`, `bigint`, `json`, `date`, `object`,
//!   `reflect`, `proxy`, `regexp`, `map`, `set`, `weak_*`,
//!   `finalization_registry`, `disposable_stack`, `promise`, `generator`,
//!   `async_*`, `iterator`, `array_buffer`, `data_view`, `atomics`,
//!   `typed_array`, `global`, and Annex B `html_dda`).

pub(crate) mod array;
pub(crate) mod array_buffer;
pub(crate) mod async_function;
pub(crate) mod async_generator;
pub(crate) mod atomics;
pub(crate) mod bigint;
pub(crate) mod boolean;
pub(crate) mod data_view;
pub(crate) mod date;
pub(crate) mod disposable_stack;
pub(crate) mod finalization_registry;
pub(crate) mod generator;
pub(crate) mod global;
pub(crate) mod html_dda;
pub(crate) mod install;
pub(crate) mod iterator;
pub(crate) mod json;
pub(crate) mod lazy;
pub(crate) mod map;
pub(crate) mod math;
pub(crate) mod number;
pub(crate) mod object;
pub(crate) mod promise;
pub(crate) mod proxy;
pub(crate) mod reflect;
pub(crate) mod regexp;
pub(crate) mod set;
pub(crate) mod string;
pub(crate) mod symbol;
pub(crate) mod typed_array;
pub(crate) mod weak_map;
pub(crate) mod weak_ref;
pub(crate) mod weak_set;

use crate::Value;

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
