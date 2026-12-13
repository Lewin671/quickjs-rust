//! Cold layout graph links. An unobserved bound shape needs no graph allocation.
//! Parents/root links own metadata only; transitions and compact edges are weak.
use super::*;

const ENUM_STRING_YES: u8 = 1;
const ENUM_STRING_NO: u8 = 2;

#[derive(Default)]
pub(super) struct LayoutLinks {
    pub(super) parent: OnceCell<Rc<Layout>>,
    pub(super) incoming: std::cell::Cell<Option<Transition>>,
    pub(super) root: OnceCell<Rc<Layout>>,
    pub(super) transitions: RefCell<transitions::Transitions>,
    pub(super) compact_prototype: RefCell<Weak<crate::Prototype>>,
    /// Lazily cached own enumerable string keys in `[[OwnPropertyKeys]]` order
    /// for immutable shared ordinary layouts (`!dictionary && flavor == 0`).
    pub(super) own_enum_keys: OnceCell<Box<[crate::JsString]>>,
    /// Memoized presence of any enumerable own string key for shared layouts
    /// (`0` = unknown, `1` = yes, `2` = no).
    pub(super) has_enum_string_key: std::cell::Cell<u8>,
}
impl Layout {
    pub(super) fn links(&self) -> &LayoutLinks {
        self.links.get_or_init(|| {
            self.budget.add(size_of::<LayoutLinks>());
            Box::new(LayoutLinks::default())
        })
    }
    pub(super) fn parent(&self) -> Option<&Rc<Layout>> {
        self.links.get()?.parent.get()
    }
    pub(super) fn incoming(&self) -> Option<Transition> {
        self.links.get().and_then(|links| links.incoming.get())
    }
    pub(super) fn known_root(&self) -> Option<&Rc<Layout>> {
        self.links.get()?.root.get()
    }
    pub(super) fn set_parent(&self, parent: Rc<Layout>, incoming: Transition) {
        assert!(self.links().parent.set(parent).is_ok());
        self.links().incoming.set(Some(incoming));
    }
    pub(super) fn set_root(&mut self, root: Rc<Layout>) {
        self.links();
        let links = self.links.get_mut().expect("layout links");
        links.root.take();
        assert!(links.root.set(root).is_ok());
    }
    pub(super) fn transition(&self, label: Transition) -> Option<Rc<Layout>> {
        self.links.get()?.transitions.borrow().get(label)
    }
    pub(super) fn has_transition(&self, label: Transition) -> bool {
        self.links
            .get()
            .is_some_and(|links| links.transitions.borrow().contains_live(label))
    }
    #[cfg(any(test, debug_assertions))]
    pub(super) fn transitions_empty(&self) -> bool {
        self.links
            .get()
            .is_none_or(|links| links.transitions.borrow().is_empty())
    }
    #[cfg(any(test, debug_assertions))]
    pub(super) fn next_order(&self) -> u32 {
        if self.dictionary {
            self.data.borrow().next_order
        } else {
            self.len as u32
        }
    }

    pub(super) fn has_any_enumerable_string_key(&self) -> bool {
        if self.len == 0 {
            return false;
        }
        if !self.dictionary
            && let Some(links) = self.links.get()
        {
            match links.has_enum_string_key.get() {
                ENUM_STRING_YES => return true,
                ENUM_STRING_NO => return false,
                _ => {}
            }
        }
        let data = self.data.borrow();
        let found = data.keys[..self.len]
            .iter()
            .zip(&data.entries[..self.len])
            .any(|(key, entry)| entry.attrs.has(Attributes::ENUMERABLE) && key.symbol().is_none());
        drop(data);
        if !self.dictionary {
            self.links().has_enum_string_key.set(if found {
                ENUM_STRING_YES
            } else {
                ENUM_STRING_NO
            });
        }
        found
    }

    pub(super) fn compute_own_enumerable_string_keys(&self) -> Vec<crate::JsString> {
        if self.len == 0 {
            return Vec::new();
        }
        let data = self.data.borrow();
        let keys = &data.keys[..self.len];
        let entries = &data.entries[..self.len];
        if !self.dictionary && data.index_count == 0 {
            let mut out = Vec::with_capacity(self.len);
            for (key, entry) in keys.iter().zip(entries.iter()) {
                if entry.attrs.has(Attributes::ENUMERABLE) && key.symbol().is_none() {
                    out.push(key.js_string().clone());
                }
            }
            return out;
        }
        let mut indices: Vec<(u32, usize)> = Vec::new();
        let mut strings: Vec<(u32, usize)> = Vec::new();
        for (pos, (key, entry)) in keys.iter().zip(entries.iter()).enumerate() {
            if !entry.attrs.has(Attributes::ENUMERABLE) || key.symbol().is_some() {
                continue;
            }
            if let Some(index) = key.array_index() {
                indices.push((index, pos));
            } else {
                strings.push((entry.order, pos));
            }
        }
        if indices.len() > 1 {
            indices.sort_unstable_by_key(|(index, _)| *index);
        }
        if self.dictionary && strings.len() > 1 {
            strings.sort_unstable_by_key(|(order, _)| *order);
        }
        let mut out = Vec::with_capacity(indices.len() + strings.len());
        for (_, pos) in indices {
            out.push(keys[pos].js_string().clone());
        }
        for (_, pos) in strings {
            out.push(keys[pos].js_string().clone());
        }
        out
    }

    /// Returns the cached own enumerable string keys for an immutable shared
    /// ordinary layout (`!dictionary`).
    pub(super) fn cached_own_enum_keys(&self) -> &[crate::JsString] {
        debug_assert!(!self.dictionary);
        let links = self.links();
        links.own_enum_keys.get_or_init(|| {
            let built = self.compute_own_enumerable_string_keys();
            links.has_enum_string_key.set(if built.is_empty() {
                ENUM_STRING_NO
            } else {
                ENUM_STRING_YES
            });
            let boxed = built.into_boxed_slice();
            self.budget.add(boxed.len() * size_of::<crate::JsString>());
            boxed
        })
    }
}
