//! Bounded compilation blueprints for simple direct `eval` sources.
//!
//! Cached entries are immutable bytecode blueprints shared through [`Rc`].
//! Eligibility excludes every bytecode feature with per-evaluation identity or
//! declaration-instantiation state, so each invocation still constructs its
//! own VM frame, operand stack, and runtime values while recurring
//! expression-only sources skip parsing and compilation.

use std::cell::Cell;
use std::rc::Rc;

use qjs_parser::EvalParseContext;

use crate::{Bytecode, JsString};

const MAX_ENTRIES: usize = 64;
pub(crate) const MAX_DIRECT_EVAL_SOURCE_UNITS: usize = 4096;

#[derive(Clone)]
struct Entry {
    source: JsString,
    context: EvalParseContext,
    bytecode: Rc<Bytecode>,
    last_used: Cell<u64>,
}

/// Per-realm, LRU-bounded cache of compilation blueprints.
///
/// Checks the most recently hit entry in O(1) before falling back to a short
/// linear scan, avoiding allocating a second owned key on every lookup while
/// evicting the least-recently-used slot in place without shifting elements.
#[derive(Default)]
pub(super) struct DirectEvalCache {
    entries: Vec<Entry>,
    last_hit: Cell<usize>,
    tick: Cell<u64>,
}

impl DirectEvalCache {
    #[inline]
    fn next_tick(&self) -> u64 {
        let next = self.tick.get().wrapping_add(1);
        self.tick.set(next);
        next
    }

    pub(super) fn lookup(
        &self,
        source: &JsString,
        context: &EvalParseContext,
    ) -> Option<Rc<Bytecode>> {
        let hint = self.last_hit.get();
        if let Some(entry) = self.entries.get(hint)
            && entry.source == *source
            && entry.context == *context
        {
            let tick = self.next_tick();
            entry.last_used.set(tick);
            return Some(Rc::clone(&entry.bytecode));
        }
        for (index, entry) in self.entries.iter().enumerate() {
            if index != hint && entry.source == *source && entry.context == *context {
                let tick = self.next_tick();
                entry.last_used.set(tick);
                self.last_hit.set(index);
                return Some(Rc::clone(&entry.bytecode));
            }
        }
        None
    }

    pub(super) fn insert(
        &mut self,
        source: JsString,
        context: EvalParseContext,
        bytecode: Rc<Bytecode>,
    ) {
        if source.len_units() > MAX_DIRECT_EVAL_SOURCE_UNITS {
            return;
        }
        let tick = self.next_tick();
        if let Some((index, entry)) = self
            .entries
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| entry.source == source && entry.context == context)
        {
            entry.bytecode = bytecode;
            entry.last_used.set(tick);
            self.last_hit.set(index);
            return;
        }
        let entry = Entry {
            source,
            context,
            bytecode,
            last_used: Cell::new(tick),
        };
        if self.entries.len() < MAX_ENTRIES {
            let index = self.entries.len();
            self.entries.push(entry);
            self.last_hit.set(index);
            return;
        }
        let victim = self
            .entries
            .iter()
            .enumerate()
            .min_by_key(|(_, entry)| entry.last_used.get())
            .map_or(0, |(index, _)| index);
        self.entries[victim] = entry;
        self.last_hit.set(victim);
    }

    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for entry in &self.entries {
            visitor.visit_bytecode(&entry.bytecode);
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.last_hit.set(0);
        self.tick.set(0);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}
