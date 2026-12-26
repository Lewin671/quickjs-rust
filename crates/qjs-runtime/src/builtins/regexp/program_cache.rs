//! Realm-owned cache of compiled regular-expression bytecode programs and
//! reusable VM scratch storage.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::bytecode::{CompiledRegexp, RegExpFlags};
use super::compiler;
use super::vm::RegexpScratch;
use crate::{JsString, RuntimeError};

/// Distinct patterns kept per flag table before the table is cleared.
const MAX_ENTRIES: usize = 64;

/// Size of the pointer-identity MRU front cache checked before hashing.
const MRU_ENTRIES: usize = 4;

pub(crate) struct ProgramCache {
    /// 4-entry MRU front cache keyed by `(JsString::ptr_eq, RegExpFlags)` so
    /// repeated hot RegExp literals skip `JsString` hashing and `HashMap` lookup.
    recent: [Option<(JsString, RegExpFlags, Rc<CompiledRegexp>)>; MRU_ENTRIES],
    /// Compiled programs by source, one table per compile-time flag combination
    /// (`(i, m, s)` x `{legacy, u, v}` = 24 tables).
    programs: [HashMap<JsString, Rc<CompiledRegexp>>; 24],
    /// Sources that passed pattern validation, by their complete flags text.
    validated: HashMap<JsString, HashSet<JsString>>,
    /// The last pair validated through `is_validated_strings`: a literal in a
    /// loop passes the same constant strings every time, so this answers it
    /// with a pointer comparison instead of hashing the whole pattern.
    last_validated: Option<(JsString, JsString)>,
    /// Reusable RegExp VM scratch buffers (taken before execution and returned
    /// afterward so steady-state matching allocates zero heap buffers while
    /// keeping `RefCell` borrows released during host interrupt callbacks).
    scratch: RegexpScratch,
}

impl Default for ProgramCache {
    fn default() -> Self {
        Self {
            recent: std::array::from_fn(|_| None),
            programs: std::array::from_fn(|_| HashMap::new()),
            validated: HashMap::new(),
            last_validated: None,
            scratch: RegexpScratch::default(),
        }
    }
}

#[allow(clippy::mutable_key_type)]
impl ProgramCache {
    pub(super) fn program(
        &mut self,
        source: &JsString,
        flags: RegExpFlags,
        stack_window: Option<qjs_parser::StackWindow>,
    ) -> Result<Rc<CompiledRegexp>, RuntimeError> {
        for i in 0..MRU_ENTRIES {
            if let Some((cached_source, cached_flags, cached_program)) = &self.recent[i]
                && *cached_flags == flags
                && JsString::ptr_eq(cached_source, source)
            {
                let hit = Rc::clone(cached_program);
                if i > 0 {
                    self.recent[..=i].rotate_right(1);
                }
                return Ok(hit);
            }
        }
        self.lookup_or_compile(source, flags, stack_window)
    }

    #[cold]
    #[inline(never)]
    fn lookup_or_compile(
        &mut self,
        source: &JsString,
        flags: RegExpFlags,
        stack_window: Option<qjs_parser::StackWindow>,
    ) -> Result<Rc<CompiledRegexp>, RuntimeError> {
        let table = &mut self.programs[flags.table_index()];
        let program = if let Some(program) = table.get(source) {
            Rc::clone(program)
        } else {
            if table.len() >= MAX_ENTRIES {
                table.clear();
            }
            let compiled = Rc::new(compiler::compile_with_stack_window(
                source,
                flags,
                stack_window,
            )?);
            table.insert(source.clone(), Rc::clone(&compiled));
            compiled
        };
        self.recent.rotate_right(1);
        self.recent[0] = Some((source.clone(), flags, Rc::clone(&program)));
        Ok(program)
    }

    #[inline]
    pub(super) fn take_scratch(&mut self) -> RegexpScratch {
        std::mem::take(&mut self.scratch)
    }

    #[inline]
    pub(super) fn put_scratch(&mut self, scratch: RegexpScratch) {
        self.scratch = scratch;
    }

    pub(super) fn is_validated(&self, source: &JsString, flags: &JsString) -> bool {
        self.validated
            .get(flags)
            .is_some_and(|sources| sources.contains(source))
    }

    pub(super) fn is_validated_strings(&mut self, source: &JsString, flags: &JsString) -> bool {
        if let Some((last_source, last_flags)) = &self.last_validated
            && (JsString::ptr_eq(last_source, source) || last_source == source)
            && (JsString::ptr_eq(last_flags, flags) || last_flags == flags)
        {
            return true;
        }
        if !self.is_validated(source, flags) {
            return false;
        }
        self.last_validated = Some((source.clone(), flags.clone()));
        true
    }

    pub(super) fn mark_validated(&mut self, source: &JsString, flags: &JsString) {
        if self.validated.len() >= MAX_ENTRIES {
            self.validated.clear();
        }
        let sources = self.validated.entry(flags.clone()).or_default();
        if sources.len() >= MAX_ENTRIES {
            sources.clear();
        }
        sources.insert(source.clone());
    }
}
