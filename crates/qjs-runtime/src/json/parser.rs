//! JSON parsing and reviver source records; parse-local schema reuse has no callbacks.
mod objects;
use std::{collections::HashMap, rc::Rc};

use crate::value::{JsStringBuilder, OrderedDataPropertyBuilder, StringUnits};
use crate::{
    ArrayRef, JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value, object_prototype,
    property_value, property_value_key, to_js_string_with_env, to_length_with_env,
};

pub(crate) fn native_json_parse(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let reviver = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if is_callable(&reviver) {
        let node = parse_json_node(&source, env)?;
        let value = node.value.clone();
        let root = Value::object(crate::ObjectRef::with_prototype(
            std::collections::HashMap::new(),
            object_prototype(env),
            env.realm().atoms(),
        ));
        if let crate::ValueView::Object(obj) = root.view() {
            obj.define_property(String::new(), crate::Property::enumerable(value));
        }
        internalize_json_property(&root, &JsString::default(), &node, &reviver, env)
    } else {
        parse_json_text(&source, env)
    }
}

pub(super) const MAX_JSON_DEPTH: usize = 1024;

#[derive(Clone)]
struct JsonNode {
    value: Value,
    source: Option<JsString>,
    children: JsonNodeChildren,
}

#[derive(Clone)]
enum JsonNodeChildren {
    None,
    Array(Vec<JsonNode>),
    Object(Vec<(JsString, JsonNode)>),
}

impl Drop for JsonNodeChildren {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::None => return,
            Self::Array(children) => stack.extend(std::mem::take(children)),
            Self::Object(entries) => {
                stack.extend(std::mem::take(entries).into_iter().map(|(_, child)| child));
            }
        }
        while let Some(mut node) = stack.pop() {
            match &mut node.children {
                Self::None => {}
                Self::Array(children) => stack.extend(std::mem::take(children)),
                Self::Object(entries) => {
                    stack.extend(std::mem::take(entries).into_iter().map(|(_, child)| child));
                }
            }
        }
    }
}

fn internalize_json_property(
    holder: &Value,
    name: &JsString,
    node: &JsonNode,
    reviver: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = property_value_key(holder.clone(), &PropertyKey::String(name.clone()), env)?;
    internalize_json_property_with_value(holder, name, node, value, reviver, env, 0)
}

fn internalize_json_property_with_value(
    holder: &Value,
    name: &JsString,
    node: &JsonNode,
    value: Value,
    reviver: &Value,
    env: &mut crate::context::Context<'_>,
    depth: usize,
) -> Result<Value, RuntimeError> {
    if depth > MAX_JSON_DEPTH {
        return Err(env
            .runtime
            .stack_policy
            .stack_overflow_error(env.creation_context_ref()));
    }
    env.check_call_entry()?;
    if is_object_like(&value) {
        if is_array_object(&value)? {
            let len = to_length_with_env(property_value(value.clone(), "length", env)?, env)?;
            for i in 0..len {
                let key = JsString::from(i.to_string());
                let prop_key = PropertyKey::String(key.clone());
                let current = property_value_key(value.clone(), &prop_key, env)?;
                let child = array_child_node(node, i, &current);
                let new_element = internalize_json_property_with_value(
                    &value,
                    &key,
                    &child,
                    current,
                    reviver,
                    env,
                    depth + 1,
                )?;
                if matches!(new_element.view(), crate::ValueView::Undefined) {
                    delete_property(value.clone(), prop_key, env)?;
                } else {
                    create_data_property(value.clone(), prop_key, new_element, env)?;
                }
            }
        } else {
            let keys = enumerable_own_string_keys(value.clone(), env)?;
            for key in keys {
                let prop_key = PropertyKey::String(key.clone());
                let current = property_value_key(value.clone(), &prop_key, env)?;
                let child = object_child_node(node, &key, &current);
                let new_element = internalize_json_property_with_value(
                    &value,
                    &key,
                    &child,
                    current,
                    reviver,
                    env,
                    depth + 1,
                )?;
                if matches!(new_element.view(), crate::ValueView::Undefined) {
                    delete_property(value.clone(), prop_key, env)?;
                } else {
                    create_data_property(value.clone(), prop_key, new_element, env)?;
                }
            }
        }
    }
    crate::call_function(
        reviver.clone(),
        holder.clone(),
        vec![
            Value::string(name.clone()),
            value,
            reviver_context(node, env),
        ],
        env,
        false,
    )
}

fn is_callable(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn is_object_like(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    )
}

fn is_array_object(value: &Value) -> Result<bool, RuntimeError> {
    match value.view() {
        crate::ValueView::Array(_) => Ok(true),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(proxy),
        _ => Ok(false),
    }
}

fn array_child_node(node: &JsonNode, index: usize, current: &Value) -> JsonNode {
    if let JsonNodeChildren::Array(children) = &node.children
        && let Some(child) = children.get(index)
    {
        return child_for_current_value(child, current);
    }
    empty_node(current.clone())
}

fn object_child_node(node: &JsonNode, key: &JsString, current: &Value) -> JsonNode {
    if let JsonNodeChildren::Object(children) = &node.children {
        if let Some((_, child)) = children
            .iter()
            .rev()
            .find(|(child_key, _)| child_key == key)
        {
            return child_for_current_value(child, current);
        }
    }
    empty_node(current.clone())
}

fn child_for_current_value(child: &JsonNode, current: &Value) -> JsonNode {
    if current.same_value(&child.value) {
        child.clone()
    } else {
        empty_node(current.clone())
    }
}

fn empty_node(value: Value) -> JsonNode {
    JsonNode {
        value,
        source: None,
        children: JsonNodeChildren::None,
    }
}

fn reviver_context(node: &JsonNode, env: &crate::context::Context<'_>) -> Value {
    let context =
        ObjectRef::with_prototype(HashMap::new(), object_prototype(env), env.realm().atoms());
    if let Some(source) = &node.source {
        context.define_property(
            "source".to_owned(),
            Property::enumerable(Value::string(source.clone())),
        );
    }
    Value::object(context)
}

fn enumerable_own_string_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<JsString>, RuntimeError> {
    let keys = match value.clone().into_owned() {
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_own_keys(proxy, env)?,
        _ => crate::object::own_property_names(value.clone())
            .into_iter()
            .map(PropertyKey::String)
            .collect(),
    };
    let mut enumerable = Vec::new();
    for key in keys {
        let PropertyKey::String(name) = key else {
            continue;
        };
        let descriptor =
            own_property_descriptor(value.clone(), &PropertyKey::String(name.clone()), env)?;
        if descriptor.is_some_and(|property| property.enumerable) {
            enumerable.push(name);
        }
    }
    Ok(enumerable)
}

fn own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Proxy(proxy) => {
            let forward_key = key.clone();
            crate::proxy::proxy_get_own_property_descriptor(proxy, key, env, move |target, env| {
                crate::object::own_property_descriptor_key(target, &forward_key, env)
            })
        }
        value => {
            let value = value.into_value();
            crate::object::own_property_descriptor_key(value, key, env)
        }
    }
}

fn create_data_property(
    target: Value,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    crate::object::define_property_on_value_key(target, key, Property::enumerable(value), env)?;
    Ok(())
}

fn delete_property(
    target: Value,
    key: PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    match target.into_owned() {
        crate::ValueOwned::Object(object) => match key {
            PropertyKey::String(key) => object.delete_own_property_js(&key),
            PropertyKey::Symbol(symbol) => object.delete_own_symbol_property(&symbol),
        },
        crate::ValueOwned::Array(elements) => match key {
            PropertyKey::String(key) => {
                if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key) {
                    elements.delete_index(index)
                } else {
                    elements.delete_js_property(&key)
                }
            }
            PropertyKey::Symbol(symbol) => elements.delete_own_symbol_property(&symbol),
        },
        crate::ValueOwned::Function(function) => match key {
            PropertyKey::String(key) => crate::function_delete_own_js_property(&function, &key),
            PropertyKey::Symbol(symbol) => {
                crate::function_delete_own_symbol_property(&function, &symbol)
            }
        },
        crate::ValueOwned::Map(map) => {
            delete_property(Value::object(map.object()), key, env)?;
            true
        }
        crate::ValueOwned::Set(set) => {
            delete_property(Value::object(set.object()), key, env)?;
            true
        }
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_delete_property(proxy, &key, env)?,
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => true,
    };
    Ok(())
}

pub(crate) fn parse_json_text(
    source: &JsString,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    JsonParser::new(source.units(), env)
        .parse::<false>()
        .map(|node| node.value)
}

pub(crate) fn parse_host_json_text(
    source: &str,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if source.is_ascii() {
        JsonParser::new(StringUnits::Latin1(source.as_bytes()), env)
            .parse::<false>()
            .map(|node| node.value)
    } else {
        let js_source = JsString::from_utf8_str(source);
        JsonParser::new(js_source.units(), env)
            .parse::<false>()
            .map(|node| node.value)
    }
}

fn parse_json_node(
    source: &JsString,
    env: &crate::context::Context<'_>,
) -> Result<JsonNode, RuntimeError> {
    JsonParser::new(source.units(), env).parse::<true>()
}

#[derive(Debug, PartialEq, Eq)]
enum JsonStringScan {
    Direct {
        start: usize,
        end: usize,
    },
    /// Decode from `resume`, seeding the output with the source code units
    /// between `content_start` and `resume`.
    Decode {
        content_start: usize,
        resume: usize,
    },
}

struct JsonParser<'a> {
    source: StringUnits<'a>,
    cursor: usize,
    realm: &'a crate::function::Realm,
    stack_policy: &'a crate::stack_policy::StackPolicy,
    prototype: Option<ObjectRef>,
    nesting_depth: usize,
    object_depth: usize,
    sequences: Vec<Option<Rc<crate::value::layout::Layout>>>,
    /// Object keys seen so far, shared across sibling JSON records.
    keys: crate::value::name_hash::NameSet<JsString>,
}

/// Distinct keys a parse shares; a dictionary with more unique keys stops
/// growing the set rather than holding every key twice.
const MAX_INTERNED_KEYS: usize = 256;

impl<'a> JsonParser<'a> {
    fn new(source: StringUnits<'a>, env: &'a crate::context::Context<'_>) -> Self {
        Self {
            source,
            cursor: 0,
            realm: env.realm(),
            stack_policy: &env.runtime.stack_policy,
            prototype: object_prototype(env),
            nesting_depth: 0,
            object_depth: 0,
            sequences: Vec::new(),
            keys: Default::default(),
        }
    }

    #[inline]
    fn with_container_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, RuntimeError>,
    ) -> Result<T, RuntimeError> {
        if self.nesting_depth >= MAX_JSON_DEPTH {
            return Err(self.stack_policy.stack_overflow_error_in_realm(self.realm));
        }
        if (self.nesting_depth & 7) == 0 {
            self.stack_policy.check_call_entry_in_realm(self.realm)?;
        }
        self.nesting_depth += 1;
        let result = f(self);
        self.nesting_depth -= 1;
        result
    }

    fn parse<const PRESERVE_METADATA: bool>(mut self) -> Result<JsonNode, RuntimeError> {
        self.skip_whitespace();
        let value = self.value::<PRESERVE_METADATA>()?;
        self.skip_whitespace();
        if self.cursor == self.source.len() {
            Ok(value)
        } else {
            Err(self.syntax_error())
        }
    }

    fn value<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        self.skip_whitespace();
        match self.peek_ascii() {
            Some(b'"') => self.string_node::<PRESERVE_METADATA>(),
            Some(b'[') => self.with_container_depth(|parser| parser.array::<PRESERVE_METADATA>()),
            Some(b'{') => self.with_container_depth(|parser| parser.object::<PRESERVE_METADATA>()),
            Some(b't') => self.literal::<PRESERVE_METADATA>(b"true", Value::boolean(true)),
            Some(b'f') => self.literal::<PRESERVE_METADATA>(b"false", Value::boolean(false)),
            Some(b'n') => self.literal::<PRESERVE_METADATA>(b"null", Value::null()),
            Some(b'-' | b'0'..=b'9') => self.number::<PRESERVE_METADATA>(),
            _ => Err(self.syntax_error()),
        }
    }

    fn array<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        self.expect_byte(b'[')?;
        let mut values = Vec::new();
        let mut children = PRESERVE_METADATA.then(Vec::new);
        self.skip_whitespace();
        if self.consume_byte(b']') {
            return Ok(JsonNode {
                value: Value::array(ArrayRef::new(self.realm, Vec::new())),
                source: None,
                children: children
                    .map(JsonNodeChildren::Array)
                    .unwrap_or(JsonNodeChildren::None),
            });
        }

        loop {
            let child = self.value::<PRESERVE_METADATA>()?;
            if let Some(children) = children.as_mut() {
                values.push(child.value.clone());
                children.push(child);
            } else {
                values.push(child.value);
            }
            self.skip_whitespace();
            if self.consume_byte(b']') {
                break;
            }
            self.expect_byte(b',')?;
        }
        Ok(JsonNode {
            value: Value::array(ArrayRef::new(self.realm, values)),
            source: None,
            children: children
                .map(JsonNodeChildren::Array)
                .unwrap_or(JsonNodeChildren::None),
        })
    }

    fn object<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        if !PRESERVE_METADATA {
            return self.object_sequence();
        }
        self.expect_byte(b'{')?;
        let mut properties = OrderedDataPropertyBuilder::with_prototype(
            0,
            self.realm.atoms(),
            self.prototype.clone().map(crate::Prototype::Object),
        );
        let mut children = PRESERVE_METADATA.then(Vec::new);
        self.skip_whitespace();
        if self.consume_byte(b'}') {
            return Ok(JsonNode {
                value: Value::object(properties.finish(self.prototype.clone())),
                source: None,
                children: children
                    .map(JsonNodeChildren::Object)
                    .unwrap_or(JsonNodeChildren::None),
            });
        }

        loop {
            self.skip_whitespace();
            if self.peek_ascii() != Some(b'"') {
                return Err(self.syntax_error());
            }
            let key = self.string_key()?;
            self.skip_whitespace();
            self.expect_byte(b':')?;
            let child = self.value::<PRESERVE_METADATA>()?;
            if let Some(children) = children.as_mut() {
                properties.insert_js(&key, child.value.clone());
                children.push((key, child));
            } else {
                properties.insert_js(&key, child.value);
            }
            self.skip_whitespace();
            if self.consume_byte(b'}') {
                break;
            }
            self.expect_byte(b',')?;
        }
        Ok(JsonNode {
            value: Value::object(properties.finish(self.prototype.clone())),
            source: None,
            children: children
                .map(JsonNodeChildren::Object)
                .unwrap_or(JsonNodeChildren::None),
        })
    }

    fn string_node<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        let start = self.cursor;
        let value = self.string_value_rc()?;
        Ok(JsonNode {
            value: Value::string(value),
            source: PRESERVE_METADATA.then(|| self.source.slice_to_js_string(start, self.cursor)),
            children: JsonNodeChildren::None,
        })
    }

    fn string_key(&mut self) -> Result<JsString, RuntimeError> {
        match self.scan_string()? {
            JsonStringScan::Direct { start, end } => {
                self.cursor = end + 1;
                if let StringUnits::Latin1(bytes) = self.source
                    && bytes[start..end].is_ascii()
                {
                    let text = std::str::from_utf8(&bytes[start..end]).expect("verified ASCII");
                    if let Some(existing) = self.keys.iter().find(|k| k.eq_str(text)) {
                        return Ok(existing.clone());
                    }
                    let key = JsString::from_latin1(bytes[start..end].to_vec());
                    if self.keys.len() < MAX_INTERNED_KEYS {
                        self.keys.insert(key.clone());
                    }
                    return Ok(key);
                }
                let candidate = self.source.slice_to_js_string(start, end);
                if let Some(existing) = self.keys.get(&candidate) {
                    return Ok(existing.clone());
                }
                if self.keys.len() < MAX_INTERNED_KEYS {
                    self.keys.insert(candidate.clone());
                }
                Ok(candidate)
            }
            JsonStringScan::Decode {
                content_start,
                resume,
            } => self.decode_string(content_start, resume),
        }
    }

    fn string_value_rc(&mut self) -> Result<JsString, RuntimeError> {
        match self.scan_string()? {
            JsonStringScan::Direct { start, end } => {
                let value = self.source.slice_to_js_string(start, end);
                self.cursor = end + 1;
                Ok(value)
            }
            JsonStringScan::Decode {
                content_start,
                resume,
            } => self.decode_string(content_start, resume),
        }
    }

    /// Scans to the first code unit that requires escape decoding or control
    /// rejection without advancing past it.
    fn scan_string(&mut self) -> Result<JsonStringScan, RuntimeError> {
        self.expect_byte(b'"')?;
        let content_start = self.cursor;
        match self.source {
            StringUnits::Latin1(bytes) => {
                for (offset, &byte) in bytes[content_start..].iter().enumerate() {
                    let index = content_start + offset;
                    match byte {
                        b'"' => {
                            return Ok(JsonStringScan::Direct {
                                start: content_start,
                                end: index,
                            });
                        }
                        b'\\' | 0x00..=0x1f => {
                            return Ok(JsonStringScan::Decode {
                                content_start,
                                resume: index,
                            });
                        }
                        _ => {}
                    }
                }
                Ok(JsonStringScan::Decode {
                    content_start,
                    resume: bytes.len(),
                })
            }
            StringUnits::Wide(units) => {
                for (offset, &unit) in units[content_start..].iter().enumerate() {
                    let index = content_start + offset;
                    match unit {
                        0x0022 => {
                            return Ok(JsonStringScan::Direct {
                                start: content_start,
                                end: index,
                            });
                        }
                        0x005C | 0x0000..=0x001F => {
                            return Ok(JsonStringScan::Decode {
                                content_start,
                                resume: index,
                            });
                        }
                        _ => {}
                    }
                }
                Ok(JsonStringScan::Decode {
                    content_start,
                    resume: units.len(),
                })
            }
        }
    }

    fn decode_string(
        &mut self,
        content_start: usize,
        resume: usize,
    ) -> Result<JsString, RuntimeError> {
        let mut output = JsStringBuilder::with_capacity(resume - content_start + 8);
        if content_start < resume {
            output.push_units(self.source.subslice(content_start, resume));
        }
        self.cursor = resume;
        self.string_tail(output)
    }

    fn string_tail(&mut self, mut output: JsStringBuilder) -> Result<JsString, RuntimeError> {
        loop {
            let Some(unit) = self.next_unit() else {
                return Err(self.syntax_error());
            };
            match unit {
                0x0022 => return Ok(output.finish()),
                0x005C => {
                    let escaped = self.escape()?;
                    output.push_unit(escaped);
                }
                0x0000..=0x001F => return Err(self.syntax_error()),
                other => output.push_unit(other),
            }
        }
    }

    fn escape(&mut self) -> Result<u16, RuntimeError> {
        let Some(unit) = self.next_unit() else {
            return Err(self.syntax_error());
        };
        match unit {
            0x0022 | 0x005C | 0x002F => Ok(unit),
            0x0062 => Ok(0x0008),
            0x0066 => Ok(0x000C),
            0x006E => Ok(u16::from(b'\n')),
            0x0072 => Ok(u16::from(b'\r')),
            0x0074 => Ok(u16::from(b'\t')),
            0x0075 => self.unicode_escape(),
            _ => Err(self.syntax_error()),
        }
    }

    fn unicode_escape(&mut self) -> Result<u16, RuntimeError> {
        let mut value = 0u16;
        for _ in 0..4 {
            let Some(unit) = self.next_unit() else {
                return Err(self.syntax_error());
            };
            let digit = match unit {
                0x0030..=0x0039 => unit - 0x0030,
                0x0061..=0x0066 => unit - 0x0061 + 10,
                0x0041..=0x0046 => unit - 0x0041 + 10,
                _ => return Err(self.syntax_error()),
            };
            value = (value << 4) | digit;
        }
        Ok(value)
    }

    fn number<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        let start = self.cursor;
        self.consume_byte(b'-');
        match self.peek_ascii() {
            Some(b'0') => {
                self.advance_ascii();
                if matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                    return Err(self.syntax_error());
                }
            }
            Some(b'1'..=b'9') => {
                self.advance_ascii();
                while matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                    self.advance_ascii();
                }
            }
            _ => return Err(self.syntax_error()),
        }

        if self.consume_byte(b'.') {
            if !matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                return Err(self.syntax_error());
            }
            while matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                self.advance_ascii();
            }
        }

        if matches!(self.peek_ascii(), Some(b'e' | b'E')) {
            self.advance_ascii();
            if matches!(self.peek_ascii(), Some(b'+' | b'-')) {
                self.advance_ascii();
            }
            if !matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                return Err(self.syntax_error());
            }
            while matches!(self.peek_ascii(), Some(b'0'..=b'9')) {
                self.advance_ascii();
            }
        }

        let end = self.cursor;
        let ascii_span = self
            .source
            .subslice(start, end)
            .as_ascii_cow()
            .expect("JSON number grammar consists strictly of ASCII characters");
        let value = ascii_span.parse::<f64>().map_err(|_| self.syntax_error())?;
        Ok(JsonNode {
            value: Value::number(value),
            source: PRESERVE_METADATA.then(|| self.source.slice_to_js_string(start, end)),
            children: JsonNodeChildren::None,
        })
    }

    fn literal<const PRESERVE_METADATA: bool>(
        &mut self,
        literal: &[u8],
        value: Value,
    ) -> Result<JsonNode, RuntimeError> {
        if self.cursor + literal.len() > self.source.len() {
            return Err(self.syntax_error());
        }
        for (offset, &expected) in literal.iter().enumerate() {
            if self.source.unit_at(self.cursor + offset) != Some(u16::from(expected)) {
                return Err(self.syntax_error());
            }
        }
        let start = self.cursor;
        self.cursor += literal.len();
        Ok(JsonNode {
            value,
            source: PRESERVE_METADATA.then(|| self.source.slice_to_js_string(start, self.cursor)),
            children: JsonNodeChildren::None,
        })
    }

    #[inline(always)]
    fn expect_byte(&mut self, expected: u8) -> Result<(), RuntimeError> {
        if self.consume_byte(expected) {
            Ok(())
        } else {
            Err(self.syntax_error())
        }
    }

    #[inline(always)]
    fn consume_byte(&mut self, expected: u8) -> bool {
        debug_assert!(expected.is_ascii());
        if self.peek_ascii() == Some(expected) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn advance_ascii(&mut self) {
        debug_assert!(self.peek_ascii().is_some());
        self.cursor += 1;
    }

    #[inline(always)]
    fn skip_whitespace(&mut self) {
        while matches!(self.peek_ascii(), Some(b'\t' | b'\n' | b'\r' | b' ')) {
            self.advance_ascii();
        }
    }

    #[inline(always)]
    fn peek_ascii(&self) -> Option<u8> {
        let unit = self.source.unit_at(self.cursor)?;
        (unit < 0x80).then_some(unit as u8)
    }

    #[inline(always)]
    fn next_unit(&mut self) -> Option<u16> {
        let unit = self.source.unit_at(self.cursor)?;
        self.cursor += 1;
        Some(unit)
    }

    fn syntax_error(&self) -> RuntimeError {
        RuntimeError {
            thrown: None,
            message: "SyntaxError: JSON syntax error".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::new_realm;

    fn test_root() -> crate::context::HostRoot {
        crate::context::HostRoot::new(new_realm(HashMap::new()))
    }

    fn scan(source: &JsString) -> JsonStringScan {
        let mut root = test_root();
        let env = root.context();
        JsonParser::new(source.units(), &env)
            .scan_string()
            .expect("test source starts with a quote")
    }

    #[test]
    fn unescaped_string_fast_path_accepts_direct_runtime_content() {
        let ascii = JsString::from(r#""plain ASCII""#);
        assert_eq!(
            scan(&ascii),
            JsonStringScan::Direct {
                start: 1,
                end: ascii.len_units() - 1
            }
        );
        let unicode = JsString::from(r#""文😀""#);
        assert_eq!(
            scan(&unicode),
            JsonStringScan::Direct {
                start: 1,
                end: unicode.len_units() - 1
            }
        );

        let lone_surrogate = JsString::from_units(&[0x0022, 0xD800, 0x0022]);
        assert_eq!(
            scan(&lone_surrogate),
            JsonStringScan::Direct { start: 1, end: 2 }
        );

        let host_pua = JsString::from("\"\u{F0000}\"");
        assert_eq!(
            scan(&host_pua),
            JsonStringScan::Direct {
                start: 1,
                end: host_pua.len_units() - 1
            }
        );
    }

    #[test]
    fn unescaped_string_fast_path_defers_to_the_existing_decoder() {
        let escaped = JsString::from(r#""line\nfeed""#);
        assert_eq!(
            scan(&escaped),
            JsonStringScan::Decode {
                content_start: 1,
                resume: 5,
            }
        );
        let control = JsString::from("\"bad\u{0001}\"");
        assert_eq!(
            scan(&control),
            JsonStringScan::Decode {
                content_start: 1,
                resume: 4,
            }
        );
        let unterminated = JsString::from("\"unterminated");
        assert_eq!(
            scan(&unterminated),
            JsonStringScan::Decode {
                content_start: 1,
                resume: unterminated.len_units(),
            }
        );
    }

    #[test]
    fn string_decoder_resumes_at_tail_errors_without_rescanning_prefix() {
        let mut root = test_root();
        let env = root.context();
        let trailing_escape = JsString::from("\"long scanned prefix\\");
        let mut parser = JsonParser::new(trailing_escape.units(), &env);
        assert!(parser.string_value_rc().is_err());
        assert_eq!(parser.cursor, trailing_escape.len_units());

        let unterminated = JsString::from(format!("\"{}", "x".repeat(4096)));
        assert_eq!(
            scan(&unterminated),
            JsonStringScan::Decode {
                content_start: 1,
                resume: unterminated.len_units(),
            }
        );
        let mut parser = JsonParser::new(unterminated.units(), &env);
        assert!(parser.string_value_rc().is_err());
        assert_eq!(parser.cursor, unterminated.len_units());
    }

    #[test]
    fn unescaped_string_fast_path_preserves_parsed_keys_and_values() {
        let mut root = test_root();
        let env = root.context();
        let source = JsString::from(r#"{"文😀":"plain value"}"#);
        let value = parse_json_text(&source, &env).expect("unescaped object parses");
        let crate::ValueView::Object(value) = value.view() else {
            panic!("object expected");
        };
        assert_eq!(
            value.get("文😀"),
            Some(Value::string(JsString::from("plain value")))
        );
    }

    #[test]
    fn ascii_syntax_scanning_never_steps_into_wide_content() {
        let mut root = test_root();
        let env = root.context();
        let source = JsString::from(r#" { "文" : [ 12, "😀" ] } "#);
        assert!(parse_json_text(&source, &env).is_ok());

        let wide_num = JsString::from("12文");
        let mut parser = JsonParser::new(wide_num.units(), &env);
        assert!(parser.value::<false>().is_ok());
        assert_eq!(parser.cursor, 2);
    }

    #[test]
    fn metadata_is_retained_only_for_the_reviver_parse_mode() {
        let source = JsString::from(r#"{"items":[1,"x",true,null]}"#);
        let mut root = test_root();
        let env = root.context();

        let plain = JsonParser::new(source.units(), &env)
            .parse::<false>()
            .unwrap();
        assert!(matches!(plain.children, JsonNodeChildren::None));

        let reviver = JsonParser::new(source.units(), &env)
            .parse::<true>()
            .unwrap();
        let JsonNodeChildren::Object(properties) = &reviver.children else {
            panic!("reviver mode must retain object children");
        };
        let JsonNodeChildren::Array(items) = &properties[0].1.children else {
            panic!("reviver mode must retain array children");
        };
        assert_eq!(items[0].source.as_ref().map(|s| s.eq_str("1")), Some(true));
        assert_eq!(
            items[1].source.as_ref().map(|s| s.eq_str("\"x\"")),
            Some(true)
        );
        assert_eq!(
            items[2].source.as_ref().map(|s| s.eq_str("true")),
            Some(true)
        );
        assert_eq!(
            items[3].source.as_ref().map(|s| s.eq_str("null")),
            Some(true)
        );
    }

    #[test]
    fn preserves_pua_pairs_and_lone_surrogates_without_collision() {
        let mut root = test_root();
        let env = root.context();
        let host = parse_host_json_text("\"\u{F0000}\"", &env).expect("host JSON parses");
        let crate::ValueView::String(host) = host.view() else {
            panic!("host JSON string expected");
        };
        assert_eq!(host.to_code_units(), vec![0xDB80, 0xDC00]);

        let source = JsString::from_units(&[0x0022, 0xDB80, 0xDC00, 0xD800, 0x0022]);
        let runtime = parse_json_text(&source, &env).expect("runtime JSON parses");
        let crate::ValueView::String(runtime) = runtime.view() else {
            panic!("runtime JSON string expected");
        };
        assert_eq!(runtime.to_code_units(), vec![0xDB80, 0xDC00, 0xD800]);
    }
}
