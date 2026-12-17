use crate::{
    JsString, ObjectRef, PreferredType, RuntimeError, Value, number, symbol, to_primitive_with_hint,
};

#[derive(Clone, Debug)]
pub(crate) enum PropertyKey {
    /// Canonical ECMAScript array index (`0..u32::MAX - 1`). Avoids heap string
    /// allocation across `Get` / `Set` / `Has` / `Define` / `Delete` and allows
    /// zero-parse routing straight to `Array`, `TypedArray`, `String`, and
    /// `ObjectRef` index probes.
    Index(u32),
    String(JsString),
    Symbol(ObjectRef),
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<PropertyKey>() == 16);
};

impl PropertyKey {
    /// Constructs a `PropertyKey` from a `usize` index without heap allocation
    /// for every canonical array index (`< u32::MAX`).
    #[inline(always)]
    pub(crate) fn from_index(index: usize) -> Self {
        if let Ok(idx) = u32::try_from(index)
            && idx < u32::MAX
        {
            Self::Index(idx)
        } else {
            Self::String(JsString::from(index.to_string()))
        }
    }

    /// Formats a `u32` canonical array index into a stack buffer with zero heap
    /// allocation.
    #[inline]
    pub(crate) fn format_u32_stack(index: u32, buf: &mut [u8; 16]) -> &str {
        let mut cursor = buf.len();
        let mut remaining = index;
        loop {
            cursor -= 1;
            buf[cursor] = b'0' + (remaining % 10) as u8;
            remaining /= 10;
            if remaining == 0 {
                break;
            }
        }
        std::str::from_utf8(&buf[cursor..]).expect("decimal array indices are ASCII")
    }

    /// Converts a canonical `u32` index to a `JsString` via a stack buffer.
    #[inline]
    pub(crate) fn index_to_js_string(index: u32) -> JsString {
        let mut buf = [0_u8; 16];
        JsString::from_utf8_str(Self::format_u32_stack(index, &mut buf))
    }

    /// Returns the canonical array index if this key is `Index(i)` or a
    /// canonical array-index `String`.
    #[inline]
    pub(crate) fn as_array_index(&self) -> Option<u32> {
        match self {
            Self::Index(i) => Some(*i),
            Self::String(s) => crate::value::array_index_property_key_js(s).map(|i| i as u32),
            Self::Symbol(_) => None,
        }
    }

    /// Returns the JS string representation for string or index keys, or `None`
    /// for symbol keys.
    #[inline]
    pub(crate) fn to_js_string(&self) -> Option<JsString> {
        match self {
            Self::String(s) => Some(s.clone()),
            Self::Index(i) => Some(Self::index_to_js_string(*i)),
            Self::Symbol(_) => None,
        }
    }

    /// Converts this key into its observable JavaScript value (String or Symbol).
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Index(i) => Value::string(Self::index_to_js_string(i)),
            Self::String(key) => Value::string(key),
            Self::Symbol(symbol) => Value::object(symbol),
        }
    }
}

impl From<JsString> for PropertyKey {
    #[inline]
    fn from(key: JsString) -> Self {
        Self::String(key)
    }
}

impl From<String> for PropertyKey {
    #[inline]
    fn from(key: String) -> Self {
        Self::String(JsString::from(key))
    }
}

impl From<&str> for PropertyKey {
    #[inline]
    fn from(key: &str) -> Self {
        Self::String(JsString::from(key))
    }
}

pub(crate) fn to_property_key_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<PropertyKey, RuntimeError> {
    let value = match try_to_property_key_without_coercion(value) {
        Ok(key) => return Ok(key),
        Err(value) => value,
    };
    let primitive = match value.into_owned() {
        value @ (crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_)) => {
            to_primitive_with_hint(value.into_value(), PreferredType::String, env)?
        }
        value => value.into_value(),
    };

    try_to_property_key_without_coercion(primitive).map_err(|_| RuntimeError {
        thrown: None,
        message: "unsupported property key".to_owned(),
    })
}

/// Converts values whose property-key conversion cannot execute JavaScript.
/// Object-like values are returned unchanged for the caller's coercion path.
///
/// Canonical array-index numbers (`0..u32::MAX - 1`, including `-0.0` which
/// maps to `"0"`) and canonical array-index strings produce
/// `PropertyKey::Index(u32)` with zero allocation. Non-array-index numbers
/// and strings (`-1`, `1.5`, `"-0"`, `"01"`, `"4294967295"`) stay
/// `PropertyKey::String` so TypedArray `CanonicalNumericIndexString` semantics
/// remain exact.
pub(crate) fn try_to_property_key_without_coercion(value: Value) -> Result<PropertyKey, Value> {
    match value.into_owned() {
        crate::ValueOwned::String(value) => {
            if let Some(index) = crate::value::array_index_property_key_js(&value) {
                Ok(PropertyKey::Index(index as u32))
            } else {
                Ok(PropertyKey::String(value))
            }
        }
        crate::ValueOwned::Number(number) => {
            let idx = number as u32;
            if idx < u32::MAX && f64::from(idx) == number {
                Ok(PropertyKey::Index(idx))
            } else {
                Ok(PropertyKey::String(
                    number::number_to_js_string(number).into(),
                ))
            }
        }
        crate::ValueOwned::BigInt(value) => {
            use num_traits::ToPrimitive;
            if let Some(idx) = value.to_u32()
                && idx < u32::MAX
            {
                Ok(PropertyKey::Index(idx))
            } else {
                Ok(PropertyKey::String(value.to_string().into()))
            }
        }
        crate::ValueOwned::Boolean(true) => Ok(PropertyKey::String("true".into())),
        crate::ValueOwned::Boolean(false) => Ok(PropertyKey::String("false".into())),
        crate::ValueOwned::Null => Ok(PropertyKey::String("null".into())),
        crate::ValueOwned::Undefined => Ok(PropertyKey::String("undefined".into())),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Ok(PropertyKey::Symbol(object))
        }
        value @ (crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_)) => {
            let value = value.into_value();
            Err(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{PropertyKey, try_to_property_key_without_coercion};
    use crate::{JsString, ObjectRef, Value};

    #[test]
    fn primitive_property_keys_need_no_observable_coercion() {
        for (value, expected) in [
            (Value::string("name".into()), "name"),
            (Value::string("-0".into()), "-0"),
            (Value::string("01".into()), "01"),
            (Value::number(12.5), "12.5"),
            (Value::number(-1.0), "-1"),
            (Value::number(f64::from(u32::MAX)), "4294967295"),
            (Value::boolean(true), "true"),
            (Value::boolean(false), "false"),
            (Value::null(), "null"),
            (Value::undefined(), "undefined"),
        ] {
            let Ok(PropertyKey::String(actual)) = try_to_property_key_without_coercion(value)
            else {
                panic!("expected a string property key for {expected}");
            };
            assert_eq!(actual, expected);
        }

        for (value, expected) in [
            (Value::number(0.0), 0),
            (Value::number(-0.0), 0),
            (Value::number(7.0), 7),
            (Value::string("0".into()), 0),
            (Value::string("42".into()), 42),
            (Value::bigint(42.into()), 42),
        ] {
            let Ok(PropertyKey::Index(actual)) = try_to_property_key_without_coercion(value) else {
                panic!("expected an index property key for {expected}");
            };
            assert_eq!(actual, expected);
        }

        let lone = JsString::from_code_unit(0xD800);
        let Ok(PropertyKey::String(actual)) =
            try_to_property_key_without_coercion(Value::string(lone.clone()))
        else {
            panic!("expected lone-surrogate string key");
        };
        assert!(JsString::ptr_eq(&actual, &lone));
    }

    #[test]
    fn ordinary_objects_still_require_observable_coercion() {
        let domain = crate::property::atom::AtomDomain::new();
        let object = ObjectRef::new(HashMap::new(), &domain);
        let Err(returned) = try_to_property_key_without_coercion(Value::object(object.clone()))
        else {
            panic!("expected the object coercion path");
        };
        let Some(returned) = returned.into_object() else {
            panic!("expected an object value");
        };
        assert!(object.ptr_eq(&returned));
    }

    #[test]
    fn index_boundary_coercion_preserves_canonical_numeric_index_semantics() {
        let max_array_index = u32::MAX - 1;
        assert!(matches!(
            try_to_property_key_without_coercion(Value::number(f64::from(max_array_index))),
            Ok(PropertyKey::Index(i)) if i == max_array_index
        ));
        assert!(matches!(
            try_to_property_key_without_coercion(Value::string(max_array_index.to_string().into())),
            Ok(PropertyKey::Index(i)) if i == max_array_index
        ));

        for (value, expected) in [
            (Value::number(f64::from(u32::MAX)), "4294967295"),
            (Value::string("4294967295".into()), "4294967295"),
            (Value::number(-1.0), "-1"),
            (Value::number(1.5), "1.5"),
            (Value::string("-0".into()), "-0"),
            (Value::string("01".into()), "01"),
            (Value::number(f64::NAN), "NaN"),
            (Value::number(f64::INFINITY), "Infinity"),
        ] {
            let Ok(PropertyKey::String(actual)) = try_to_property_key_without_coercion(value)
            else {
                panic!("expected string property key for {expected}");
            };
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn property_key_index_end_to_end_semantics_across_receivers() {
        let script = r#"
            // 1. Proxy traps MUST always observe typeof key === "string"
            const trapTypes = [];
            const target = { 0: 10, 1: 20 };
            const proxy = new Proxy(target, {
                get(t, p, r) { trapTypes.push("get:" + typeof p + ":" + p); return Reflect.get(t, p, r); },
                set(t, p, v, r) { trapTypes.push("set:" + typeof p + ":" + p); return Reflect.set(t, p, v, r); },
                has(t, p) { trapTypes.push("has:" + typeof p + ":" + p); return Reflect.has(t, p); },
                deleteProperty(t, p) { trapTypes.push("del:" + typeof p + ":" + p); return Reflect.deleteProperty(t, p); },
                defineProperty(t, p, d) { trapTypes.push("def:" + typeof p + ":" + p); return Reflect.defineProperty(t, p, d); },
                getOwnPropertyDescriptor(t, p) { trapTypes.push("gopd:" + typeof p + ":" + p); return Reflect.getOwnPropertyDescriptor(t, p); },
            });
            if (proxy[0] !== 10) throw new Error("proxy get");
            proxy[1] = 25;
            if (!(0 in proxy)) throw new Error("proxy has");
            Object.defineProperty(proxy, 2, { value: 30, writable: true, enumerable: true, configurable: true });
            if (Object.getOwnPropertyDescriptor(proxy, 2).value !== 30) throw new Error("proxy gopd");
            if (!delete proxy[2]) throw new Error("proxy del");
            if (!Reflect.has(proxy, -0)) throw new Error("proxy -0");
            const expectedTraps = "get:string:0,set:string:1,gopd:string:1,def:string:1,has:string:0,def:string:2,gopd:string:2,del:string:2,has:string:0";
            if (trapTypes.join(",") !== expectedTraps) throw new Error("traps: " + trapTypes.join(","));

            // 2. TypedArray: valid, OOB, -0 vs "-0", 1.5, RAB shrink, detached
            const ta = new Int32Array([11, 22, 33]);
            if (Reflect.get(ta, 1) !== 22) throw new Error("ta get");
            if (Reflect.get(ta, -0) !== 11) throw new Error("ta -0");
            if (Reflect.get(ta, "-0") !== undefined) throw new Error("ta str -0");
            if (Reflect.has(ta, "-0") !== false) throw new Error("ta has str -0");
            if (Reflect.has(ta, 1.5) !== false) throw new Error("ta has 1.5");
            if (Reflect.has(ta, 5) !== false) throw new Error("ta has oob");
            if (!Object.prototype.hasOwnProperty.call(ta, 2)) throw new Error("ta hasOwn 2");
            if (Object.prototype.hasOwnProperty.call(ta, 3)) throw new Error("ta hasOwn 3");
            if (Reflect.deleteProperty(ta, 0) !== false) throw new Error("ta del valid");
            if (Reflect.deleteProperty(ta, 5) !== true) throw new Error("ta del oob");
            if (!Reflect.set(ta, 0, 99) || ta[0] !== 99) throw new Error("ta set");
            if (Reflect.defineProperty(ta, 1, { value: 77, writable: true, enumerable: true, configurable: true }) !== true || ta[1] !== 77) {
                throw new Error("ta def");
            }
            if (Reflect.defineProperty(ta, 5, { value: 1 }) !== false) throw new Error("ta def oob");
            const rab = new ArrayBuffer(16, { maxByteLength: 32 });
            const rta = new Int32Array(rab);
            rta[3] = 44;
            rab.resize(8);
            if (Reflect.has(rta, 3) !== false || Reflect.get(rta, 3) !== undefined) throw new Error("rab shrink");
            if (Reflect.deleteProperty(rta, 3) !== true) throw new Error("rab del oob");
            const ab = new ArrayBuffer(8);
            const dta = new Int32Array(ab);
            ab.transfer();
            if (Reflect.has(dta, 0) !== false || Reflect.get(dta, 0) !== undefined) throw new Error("detached ta");
            if (Reflect.deleteProperty(dta, 0) !== true) throw new Error("detached ta del");

            // 3. String exotic numeric properties
            if (!Object.prototype.hasOwnProperty.call("abc", 1)) throw new Error("str hasOwn 1");
            if (Object.prototype.hasOwnProperty.call("abc", 3)) throw new Error("str hasOwn 3");
            if (Reflect.get(Object("abc"), 2) !== "c") throw new Error("str obj get");
            if (Reflect.deleteProperty(Object("abc"), 0) !== false) throw new Error("str obj del");

            // 4. Object numeric keys, prototype chain, object rest, fromEntries, groupBy, descriptors
            const proto = { 1: "inherited" };
            const obj = Object.create(proto);
            obj[0] = "own0";
            obj[2] = "own2";
            if (Reflect.get(obj, 1) !== "inherited") throw new Error("obj proto get");
            if (!Reflect.has(obj, 1) || Object.prototype.hasOwnProperty.call(obj, 1)) throw new Error("obj proto has");
            const { 0: zero, ...rest } = obj;
            if (zero !== "own0" || rest[0] !== undefined || rest[2] !== "own2") throw new Error("obj rest");
            const fe = Object.fromEntries([[0, "x"], [1, "y"]]);
            if (fe[0] !== "x" || fe[1] !== "y") throw new Error("fromEntries");
            const gb = Object.groupBy([10, 11, 20], x => Math.floor(x / 10));
            if (gb[1].join(",") !== "10,11" || gb[2].join(",") !== "20") throw new Error("groupBy");
            const descs = Object.getOwnPropertyDescriptors(fe);
            if (descs[0].value !== "x" || descs[1].value !== "y") throw new Error("gopds");

            // 5. Mapped arguments & Array builtins / JSON
            function mapped(a, b) {
                Reflect.set(arguments, 0, 100);
                if (a !== 100 || Reflect.get(arguments, 0) !== 100) throw new Error("mapped set/get");
                Reflect.deleteProperty(arguments, 1);
                if (Reflect.has(arguments, 1) || b !== 2) throw new Error("mapped del");
                return a + b;
            }
            if (mapped(1, 2) !== 102) throw new Error("mapped");
            const sparse = [1, , 3];
            sparse.tag = "ok";
            if (JSON.stringify(sparse) !== "[1,null,3]") throw new Error("json sparse");
            const parsed = JSON.parse("[1,2,3]", (k, v) => k === "1" ? undefined : v);
            if (parsed.length !== 3 || (1 in parsed) || parsed[2] !== 3) throw new Error("json parse reviver");

            // 6. Symbol primitive receiver rejects Reflect.set, and class computed numeric accessors merge
            const sym = Symbol("s");
            if (Reflect.set({}, 0, 42, sym) !== false) throw new Error("symbol receiver index set");
            if (Reflect.set({}, "a", 42, sym) !== false) throw new Error("symbol receiver string set");
            if (Reflect.set({}, Symbol("k"), 42, sym) !== false) throw new Error("symbol receiver sym set");
            class Acc {
                #v = 0;
                get [0]() { return this.#v; }
                set [0](x) { this.#v = x; }
                static #sv = 1;
                static get [0]() { return this.#sv; }
                static set [0](x) { this.#sv = x; }
            }
            const acc = new Acc();
            acc[0] = 55;
            Acc[0] = 66;
            if (acc[0] !== 55 || Acc[0] !== 66) throw new Error("class numeric accessor merge");
            "ok";
        "#;
        let mut root = crate::context::HostRoot::script();
        let parsed = qjs_parser::parse_script(script).expect("parses");
        let code = crate::compile_script(&parsed).expect("compiles");
        let result = crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("PropertyKey::Index end-to-end semantics should pass");
        assert_eq!(result, Value::string("ok".into()));
    }
}
