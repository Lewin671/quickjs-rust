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

pub(crate) struct ProgramCache {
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
    ) -> Result<Rc<CompiledRegexp>, RuntimeError> {
        let table = &mut self.programs[flags.table_index()];
        if let Some(program) = table.get(source) {
            return Ok(Rc::clone(program));
        }
        if table.len() >= MAX_ENTRIES {
            table.clear();
        }
        let program = Rc::new(compiler::compile(source, flags)?);
        table.insert(source.clone(), Rc::clone(&program));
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
