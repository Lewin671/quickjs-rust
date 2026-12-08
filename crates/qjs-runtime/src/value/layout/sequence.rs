//! Unobserved ordered construction. Predictions validate each key/descriptor;
//! a mismatch resumes common insertion from exactly the completed prefix.
//! Predictions come only from unique append-only construction, before exposure.
//! The builder owns its actual prototype; cached predictions own no JS edge.
use super::*;

pub(crate) struct DataSequence {
    phase: Phase,
    seen: usize,
    indices: usize,
}
enum Phase {
    Predicted {
        layout: Rc<Layout>,
        values: ValueSlots,
        accessors: Option<Box<AccessorSlots>>,
        prototype: Option<crate::Prototype>,
    },
    Generic(NamedStore),
}
#[derive(Clone, Copy)]
enum Key<'a> {
    Text(&'a str),
    Latin1(&'a [u8]),
    Js(&'a crate::JsString),
    Symbol(&'a crate::ObjectRef),
}
impl DataSequence {
    pub(crate) fn new(
        prediction: Option<Rc<Layout>>,
        domain: &AtomDomain,
        prototype: Option<crate::Prototype>,
    ) -> Self {
        let prediction = prediction.filter(|layout| {
            domain.ic_policy().enabled
                && layout.domain.ptr_eq(domain)
                && !layout.dictionary
                && layout.matches_prototype(prototype.as_ref(), 0)
        });
        let phase = if let Some(layout) = prediction {
            let mut values = ValueSlots::empty();
            values.reserve(layout.len);
            Phase::Predicted {
                layout,
                values,
                accessors: None,
                prototype,
            }
        } else {
            Phase::Generic(NamedStore::empty_with_prototype(domain, prototype, 0))
        };
        Self {
            phase,
            seen: 0,
            indices: 0,
        }
    }
    pub(crate) fn insert(&mut self, key: &str, value: Value) {
        self.insert_property(key, Property::enumerable(value));
    }
    pub(crate) fn insert_latin1(&mut self, key: &[u8], value: Value) {
        self.define(Key::Latin1(key), Property::enumerable(value));
    }
    pub(crate) fn insert_js(&mut self, key: &crate::JsString, value: Value) {
        self.insert_js_property(key, Property::enumerable(value));
    }
    pub(crate) fn insert_property(&mut self, key: &str, property: Property) {
        self.define(Key::Text(key), property);
    }
    pub(crate) fn insert_js_property(&mut self, key: &crate::JsString, property: Property) {
        self.define(Key::Js(key), property);
    }
    pub(crate) fn insert_symbol(&mut self, key: &crate::ObjectRef, property: Property) {
        self.define(Key::Symbol(key), property);
    }
    fn define(&mut self, key: Key<'_>, property: Property) {
        if let Phase::Predicted {
            layout,
            values,
            accessors,
            prototype,
        } = &mut self.phase
        {
            let matches = {
                let data = layout.data.borrow();
                let position = values.len();
                data.keys
                    .get(position)
                    .filter(|expected| {
                        position < layout.len
                            && match key {
                                Key::Text(text) => {
                                    expected.string().is_some_and(|s| s.eq_str(text))
                                }
                                Key::Latin1(bytes) => {
                                    expected.string().is_some_and(|s| s.eq_latin1(bytes))
                                }
                                Key::Js(js) => expected.string() == Some(js),
                                Key::Symbol(symbol) => {
                                    expected.symbol().is_some_and(|s| s.ptr_eq(symbol))
                                }
                            }
                            && data.entries[position].attrs == Attributes::of(&property)
                    })
                    .map(|expected| expected.array_index().is_some())
            };
            if let Some(index) = matches {
                if let Some(pair) = property.shared_accessors() {
                    accessors
                        .get_or_insert_with(|| Box::new(HashMap::new()))
                        .insert(values.len() as u32, pair);
                    values.push(Value::undefined());
                } else {
                    values.push(property.value);
                }
                self.indices += usize::from(index);
                self.seen += 1;
                return;
            }
            let mut prefix: &Rc<Layout> = layout;
            while prefix.len > values.len() {
                prefix = prefix.parent().expect("append-only prediction");
            }
            self.phase = Phase::Generic(NamedStore::from_slot_parts(
                prefix.clone(),
                std::mem::replace(values, ValueSlots::empty()),
                accessors.take(),
                prototype.take(),
            ));
        }
        let Phase::Generic(store) = &mut self.phase else {
            unreachable!()
        };
        let (added, index) = match key {
            Key::Text(text) => (
                store.insert_text(text, property),
                crate::value::array_index_property_key(text).is_some(),
            ),
            Key::Latin1(bytes) => (
                store.insert_latin1(bytes, property),
                crate::value::array_index_from_latin1_bytes(bytes).is_some(),
            ),
            Key::Js(js) => (
                store.insert_js_string(js, property),
                crate::value::array_index_property_key_js(js).is_some(),
            ),
            Key::Symbol(symbol) => {
                let key = store.domain().intern_symbol(symbol);
                let lookup = store.lookup(&key).expect("own domain");
                let added = lookup.position.is_none();
                lookup.define(property);
                (added, false)
            }
        };
        self.indices += usize::from(added && index);
        self.seen += 1;
    }
    /// Finish without acquiring another layout handle for an unused prediction.
    pub(crate) fn finish_store(self) -> (NamedStore, usize) {
        let store = match self.phase {
            Phase::Predicted {
                mut layout,
                values,
                accessors,
                prototype,
            } => {
                while layout.len > values.len() {
                    layout = layout.parent().expect("prefix").clone();
                }
                NamedStore::from_slot_parts(layout, values, accessors, prototype)
            }
            Phase::Generic(store) => store,
        };
        (store, self.indices)
    }
    pub(crate) fn finish(self) -> (NamedStore, Option<Rc<Layout>>, usize) {
        let seen = self.seen;
        let (mut store, indices) = self.finish_store();
        let prediction = if store.len() == seen
            && !store.layout.dictionary
            && store.domain().ic_policy().enabled
        {
            store.materialize_layout();
            Some(store.layout.clone())
        } else {
            None
        };
        (store, prediction, indices)
    }
}
