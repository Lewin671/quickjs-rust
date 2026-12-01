//! Realm-owned cache of compiled regular-expression programs.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::matcher::PreparedRegexp;
use crate::JsString;

/// Distinct patterns kept per table before the table is cleared.
const MAX_ENTRIES: usize = 64;

#[derive(Default)]
pub(crate) struct ProgramCache {
    /// Programs by source, one table per combination of the matching flags
    /// (`i`, `u`/`v`, `s`, `m`).
    programs: [HashMap<JsString, Rc<PreparedRegexp>>; 16],
    /// Sources that passed pattern validation, by their complete flags text.
    validated: HashMap<JsString, HashSet<JsString>>,
    /// The last pair validated through `is_validated_strings`: a literal in a
    /// loop passes the same constant strings every time, so this answers it
    /// with a pointer comparison instead of hashing the whole pattern.
    last_validated: Option<(JsString, JsString)>,
}

#[allow(clippy::mutable_key_type)]
impl ProgramCache {
    pub(super) fn program(
        &mut self,
        source: &JsString,
        ignore_case: bool,
        unicode: bool,
        dot_all: bool,
        multiline: bool,
    ) -> Rc<PreparedRegexp> {
        let table = &mut self.programs[usize::from(ignore_case)
            | usize::from(unicode) << 1
            | usize::from(dot_all) << 2
            | usize::from(multiline) << 3];
        if let Some(program) = table.get(source) {
            return Rc::clone(program);
        }
        if table.len() >= MAX_ENTRIES {
            table.clear();
        }
        let program = Rc::new(PreparedRegexp::new(
            source,
            ignore_case,
            unicode,
            dot_all,
            multiline,
        ));
        table.insert(source.clone(), Rc::clone(&program));
        program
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
