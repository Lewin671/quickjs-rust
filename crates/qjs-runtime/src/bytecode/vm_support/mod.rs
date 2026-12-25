//! Non-hot VM runtime support modules (calls, classes, generators, iterators,
//! modules, scopes, properties, disposal, and error helpers).
//!
//! Separated from the canonical `bytecode/vm/` hot dispatch core so every
//! `.qjs_hot.*` symbol remains untouched at its pinned module path.

pub(in crate::bytecode) mod binding_debug;
pub(in crate::bytecode) mod bindings;
pub(in crate::bytecode) mod call;
pub(in crate::bytecode) mod call_context;
pub(in crate::bytecode) mod call_fast;
pub(in crate::bytecode) mod call_indirect;
pub(in crate::bytecode) mod call_lazy_args;
pub(in crate::bytecode) mod capture;
pub(in crate::bytecode) mod class;
pub(in crate::bytecode) mod class_region;
pub(in crate::bytecode) mod context;
pub(in crate::bytecode) mod direct_upvalues;
pub(in crate::bytecode) mod dispose;
pub(in crate::bytecode) mod errors;
pub(in crate::bytecode) mod fast_native;
pub(in crate::bytecode) mod frame_bindings;
pub(in crate::bytecode) mod frame_init;
pub(in crate::bytecode) mod frame_pool;
pub(in crate::bytecode) mod frame_program;
pub(in crate::bytecode) mod generator;
pub(in crate::bytecode) mod import;
pub(in crate::bytecode) mod iter;
pub(crate) mod iter_fast;
#[cfg(test)]
mod iter_fast_tests;
pub(in crate::bytecode) mod jobs;
pub(in crate::bytecode) mod literals;
pub(in crate::bytecode) mod module;
pub(in crate::bytecode) mod ops;
pub(in crate::bytecode) mod private;
pub(in crate::bytecode) mod props;
pub(in crate::bytecode) mod references;
pub(in crate::bytecode) mod result;
pub(in crate::bytecode) mod scopes;
pub(in crate::bytecode) mod set;
pub(in crate::bytecode) mod string_append;
pub(in crate::bytecode) mod try_ops;
pub(in crate::bytecode) mod with;
