//! Direct `dst`-writing named-property IC read paths for non-ordinary receivers
//! (`Function`, `Array`, `Map`, `Set`), avoiding `Option<Value>` `sret` copies
//! and cold fallback hops on monomorphic and polymorphic sites.
use super::*;

impl CacheData {
    /// Direct monomorphic own-data / prototype-constant read for `Function`
    /// receivers (`moment.fn`, `fn.call`, etc.), avoiding `NamedTarget` enum
    /// dispatch and `Option<Value>` `sret` copies while staying outside
    /// `Vm::dispatch`.
    #[inline(never)]
    pub(in crate::bytecode) fn get_function_into(
        &self,
        func: &crate::Function,
        dst: &mut Value,
    ) -> bool {
        let target = NamedTarget::Function(func);
        if let Some(entry) = self.hot_mono() {
            if (entry.flags & 7) == ACCESSOR {
                return false;
            }
            let kind_own = entry.flags & (7 | OWN);
            if kind_own == DATA | OWN {
                let hit = func.load_own_version_slot_into(&entry.version, entry.slot as usize, dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_hot(entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if kind_own == DATA
                && let Some(chain) = entry.chain.as_deref()
                && let Some(constant) = chain.constant.as_ref()
            {
                let hit = func.named_matches(&entry.version)
                    && chain.validity.is_valid()
                    && constant.copy_data_into(dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_hot(entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if (entry.flags & 7) == MISSING {
                if entry.matches(target) {
                    #[cfg(debug_assertions)]
                    self.verify_hot(entry, target);
                    crate::bytecode::frame_bank::clear_slot(dst);
                    count_event(target, Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return false;
            }
        }
        self.get_function_other_into(func, dst)
    }

    /// Non-`MonoFirst` read path for `Function` receivers (`SharedPoly`, `Poly`,
    /// `Mono`), writing own-data, prototype-constant (`fn.call`/`fn.apply` across
    /// arrow/regular/native flavors), and missing hits directly into `dst` without
    /// routing through `#[cold] data_value_slow` or `Option<Value>` `sret`.
    #[inline(never)]
    fn get_function_other_into(&self, func: &crate::Function, dst: &mut Value) -> bool {
        let target = NamedTarget::Function(func);
        let state = self.state.borrow();
        let ways: &[Entry] = match &state.entries {
            Entries::SharedPoly(poly) => &poly.entries,
            Entries::Poly(entries) => &entries[..],
            Entries::Mono(entry) => std::slice::from_ref(entry.as_ref()),
            _ => {
                drop(state);
                return if let Some(val) = self.data_value_other(target) {
                    crate::bytecode::frame_bank::store_slot(dst, val);
                    true
                } else {
                    false
                };
            }
        };
        enum FuncPolyMatch {
            OwnValue(Value),
            EntryIndex(usize),
            EmptyStorage,
            Miss,
        }
        let step = func.with_named(|store_opt| {
            let Some(store) = store_opt else {
                return FuncPolyMatch::EmptyStorage;
            };
            for (i, entry) in ways.iter().enumerate() {
                if !entry.version.is_alive() {
                    continue;
                }
                if (entry.flags & (7 | OWN)) == DATA | OWN {
                    if store.matches_own_version(&entry.version)
                        && let Some(val) = store.slot_value(entry.slot as usize)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_entry(&state, entry, target);
                        return FuncPolyMatch::OwnValue(
                            crate::bytecode::frame_bank::clone_value_fast(val),
                        );
                    }
                    continue;
                }
                if store.matches_version(&entry.version) {
                    return FuncPolyMatch::EntryIndex(i);
                }
            }
            FuncPolyMatch::Miss
        });
        let matched_idx = match step {
            FuncPolyMatch::OwnValue(val) => {
                drop(state);
                crate::bytecode::frame_bank::store_slot(dst, val);
                count_event(target, Event::Hit);
                return true;
            }
            FuncPolyMatch::EntryIndex(i) => Some(i),
            FuncPolyMatch::EmptyStorage => ways.iter().position(|entry| {
                let kind_own = entry.flags & (7 | OWN);
                (kind_own == DATA || (entry.flags & 7) == MISSING)
                    && func.named_matches(&entry.version)
            }),
            FuncPolyMatch::Miss => None,
        };
        if let Some(i) = matched_idx {
            let entry = &ways[i];
            let kind = entry.flags & 7;
            if kind == ACCESSOR {
                return false;
            }
            if (entry.flags & (7 | OWN)) == DATA
                && let Some(chain) = entry.chain.as_deref()
                && chain.validity.is_valid()
                && let Some(constant) = chain.constant.as_ref()
            {
                let hit = constant.copy_data_into(dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_entry(&state, entry, target);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if kind == MISSING && entry.chain.as_deref().is_none_or(|c| c.validity.is_valid()) {
                #[cfg(debug_assertions)]
                self.verify_entry(&state, entry, target);
                drop(state);
                crate::bytecode::frame_bank::clear_slot(dst);
                count_event(target, Event::Hit);
                return true;
            }
        }
        if let Some(val) = self.data_value_slow(&state, target) {
            drop(state);
            crate::bytecode::frame_bank::store_slot(dst, val);
            true
        } else {
            false
        }
    }

    /// Writes a cached data value for non-ordinary receivers (`Array`,
    /// `Function`, `Map`, `Set`) directly into `dst`, avoiding `Option<Value>`
    /// `sret` copies on hot prototype-constant method lookups while staying
    /// out-of-line so `try_fast_get_method_named` stays compact.
    #[inline(never)]
    pub(in crate::bytecode) fn get_value_into(&self, value: &Value, dst: &mut Value) -> bool {
        value
            .with_named_target(|target| {
                if let Some(entry) = self.hot_mono() {
                    if (entry.flags & 7) == ACCESSOR {
                        return false;
                    }
                    let kind_own = entry.flags & (7 | OWN);
                    if kind_own == DATA
                        && let Some(chain) = entry.chain.as_deref()
                        && let Some(constant) = chain.constant.as_ref()
                    {
                        let hit = entry.matches(target) && constant.copy_data_into(dst);
                        #[cfg(debug_assertions)]
                        if hit {
                            self.verify_hot(entry, target);
                        }
                        if !hit {
                            crate::diagnostics::count!(ic_misses_mono_site);
                        }
                        count_event(target, if hit { Event::Hit } else { Event::Miss });
                        return hit;
                    }
                    if kind_own == DATA | OWN {
                        if let Some(val) = self.versioned_own_value(entry, target) {
                            crate::bytecode::frame_bank::store_slot(dst, val);
                            return true;
                        }
                        return false;
                    }
                    if (entry.flags & 7) == MISSING {
                        if entry.matches(target) {
                            #[cfg(debug_assertions)]
                            self.verify_hot(entry, target);
                            crate::bytecode::frame_bank::clear_slot(dst);
                            count_event(target, Event::Hit);
                            return true;
                        }
                        crate::diagnostics::count!(ic_misses_mono_site);
                        count_event(target, Event::Miss);
                        return false;
                    }
                    if entry.flags & (7 | FIRST_HOLDER) == DATA | FIRST_HOLDER
                        && entry
                            .chain
                            .as_deref()
                            .is_some_and(|c| c.validity.is_valid())
                        && let Some(val) = target.first_prototype_data(&entry.version, entry.slot)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_hot(entry, target);
                        count_event(target, Event::Hit);
                        crate::bytecode::frame_bank::store_slot(dst, val);
                        return true;
                    }
                }
                let state = self.state.borrow();
                if let Entries::SharedPoly(poly) = &state.entries
                    && let Some(entry) = poly.entries.iter().find(|entry| {
                        (entry.flags & (7 | OWN)) == DATA
                            && entry.chain.as_deref().is_some_and(|c| c.constant.is_some())
                            && entry.matches(target)
                    })
                    && let Some(constant) = entry.chain.as_deref().and_then(|c| c.constant.as_ref())
                {
                    let hit = constant.copy_data_into(dst);
                    #[cfg(debug_assertions)]
                    if hit {
                        self.verify_entry(&state, entry, target);
                    }
                    count_event(target, if hit { Event::Hit } else { Event::Miss });
                    return hit;
                }
                drop(state);
                if let Some(val) = self.data_value_other(target) {
                    crate::bytecode::frame_bank::store_slot(dst, val);
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false)
    }
}
