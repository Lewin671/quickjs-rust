//! Hashing for `Map` and `Set` keys.
//!
//! Both collections compare keys with SameValueZero, which is neither Rust's
//! `PartialEq` for [`Value`] nor plain bit equality: `NaN` matches itself,
//! `+0` matches `-0`, strings match by UTF-16 code unit, and everything else
//! matches by reference. [`CollectionKey`] wraps a key with exactly those
//! semantics plus a hash consistent with them, so the collections can index
//! their insertion-ordered storage instead of scanning it.

use std::hash::{Hash, Hasher};

use super::Value;

/// A `Map`/`Set` key compared and hashed by SameValueZero.
#[derive(Clone, Debug)]
pub(crate) struct CollectionKey(Value);

impl CollectionKey {
    pub(crate) fn new(value: &Value) -> Self {
        Self(value.clone())
    }

    pub(crate) fn value(&self) -> &Value {
        &self.0
    }
}

impl PartialEq for CollectionKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_value_zero(&other.0)
    }
}

impl Eq for CollectionKey {}

impl Hash for CollectionKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match (self.0).view() {
            crate::ValueView::Number(number) => {
                0_u8.hash(state);
                let bits = if number.is_nan() {
                    f64::NAN.to_bits()
                } else if number == 0.0 {
                    0_f64.to_bits()
                } else {
                    number.to_bits()
                };
                bits.hash(state);
            }
            crate::ValueView::String(value) => {
                1_u8.hash(state);
                value.hash(state);
            }
            crate::ValueView::Boolean(value) => {
                2_u8.hash(state);
                value.hash(state);
            }
            crate::ValueView::Null => 3_u8.hash(state),
            crate::ValueView::Undefined => 4_u8.hash(state),
            crate::ValueView::BigInt(value) => {
                5_u8.hash(state);
                value.hash(state);
            }
            crate::ValueView::Object(value) => reference_hash(6, value.address(), state),
            crate::ValueView::Array(value) => reference_hash(7, value.address(), state),
            crate::ValueView::Function(value) => reference_hash(8, value.address(), state),
            crate::ValueView::Map(value) => reference_hash(9, value.address(), state),
            crate::ValueView::Set(value) => reference_hash(10, value.address(), state),
            crate::ValueView::Proxy(value) => reference_hash(11, value.address(), state),
        }
    }
}

fn reference_hash<H: Hasher>(tag: u8, address: usize, state: &mut H) {
    tag.hash(state);
    address.hash(state);
}

#[cfg(test)]
mod tests {
    use super::CollectionKey;
    use crate::{JsString, Value};
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn hash(value: &Value) -> u64 {
        let mut hasher = DefaultHasher::new();
        CollectionKey::new(value).hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn same_value_zero_keys_hash_alike() {
        assert_eq!(hash(&Value::number(0.0)), hash(&Value::number(-0.0)));
        assert_eq!(
            hash(&Value::number(f64::NAN)),
            hash(&Value::number(-f64::NAN))
        );
        assert_eq!(
            CollectionKey::new(&Value::number(f64::NAN)),
            CollectionKey::new(&Value::number(-f64::NAN))
        );
        assert_eq!(
            CollectionKey::new(&Value::number(0.0)),
            CollectionKey::new(&Value::number(-0.0))
        );
    }

    #[test]
    fn strings_that_share_code_units_share_a_key() {
        let pair = Value::string(JsString::from("\u{1F600}"));
        let halves = Value::string(JsString::from_units(&[0xD83D, 0xDE00]));
        assert_eq!(CollectionKey::new(&pair), CollectionKey::new(&halves));
        assert_eq!(hash(&pair), hash(&halves));

        let pua_scalar = Value::string(JsString::from("\u{F0000}"));
        let lone_surrogate = Value::string(JsString::from_code_unit(0xD800));
        assert_ne!(
            CollectionKey::new(&pua_scalar),
            CollectionKey::new(&lone_surrogate)
        );
    }

    #[test]
    fn distinct_primitives_stay_distinct() {
        assert_ne!(
            CollectionKey::new(&Value::number(1.0)),
            CollectionKey::new(&Value::boolean(true))
        );
        assert_ne!(
            CollectionKey::new(&Value::null()),
            CollectionKey::new(&Value::undefined())
        );
        assert_ne!(
            CollectionKey::new(&Value::string(JsString::from("a"))),
            CollectionKey::new(&Value::string(JsString::from("b")))
        );
    }
}
