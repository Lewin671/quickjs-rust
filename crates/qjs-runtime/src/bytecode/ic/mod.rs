//! Inline caches for property reads/writes, global bindings, and `for..in` enumeration.

pub(in crate::bytecode) mod enumerate_keys_cache;
pub(in crate::bytecode) mod global_binding_cache;
pub(crate) mod named_property_cache;
