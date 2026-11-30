//! JSON parsing and reviver source records; parse-local schema reuse has no callbacks.
mod objects;
use std::{collections::HashMap, rc::Rc};

use crate::value::OrderedDataPropertyBuilder;
use crate::{
    ArrayRef, ObjectRef, Property, PropertyKey, RuntimeError, Value, object_prototype,
    to_js_string_with_env, to_length_with_env,
};

pub(crate) fn native_json_parse(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = to_js_string_with_env(
        argument_values.first().cloned().unwrap_or(Value::Undefined),
        env,
    )?;
    let reviver = argument_values.get(1).cloned().unwrap_or(Value::Undefined);
    if is_callable(&reviver) {
        let node = parse_json_node(&source, env)?;
        let value = node.value.clone();
        let root = Value::Object(crate::ObjectRef::with_prototype(
            std::collections::HashMap::new(),
            object_prototype(env),
            env.realm().atoms(),
        ));
        if let Value::Object(ref obj) = root {
            obj.define_property(String::new(), crate::Property::enumerable(value));
        }
        internalize_json_property(&root, "", &node, &reviver, env)
    } else {
        parse_json_text(&source, env)
    }
}

pub(super) const MAX_JSON_DEPTH: usize = 1024;

#[derive(Clone)]
struct JsonNode {
    value: Value,
    source: Option<String>,
    children: JsonNodeChildren,
}

#[derive(Clone)]
enum JsonNodeChildren {
    None,
    Array(Vec<JsonNode>),
    Object(Vec<(Rc<str>, JsonNode)>),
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
    name: &str,
    node: &JsonNode,
    reviver: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = crate::property_value(holder.clone(), name, env)?;
    internalize_json_property_with_value(holder, name, node, value, reviver, env, 0)
}

fn internalize_json_property_with_value(
    holder: &Value,
    name: &str,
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
            let len =
                to_length_with_env(crate::property_value(value.clone(), "length", env)?, env)?;
            for i in 0..len {
                let key = i.to_string();
                let current = crate::property_value(value.clone(), &key, env)?;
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
                if matches!(new_element, Value::Undefined) {
                    delete_property(value.clone(), PropertyKey::String(key), env)?;
                } else {
                    create_data_property(
                        value.clone(),
                        PropertyKey::String(key),
                        new_element,
                        env,
                    )?;
                }
            }
        } else {
            let keys = enumerable_own_string_keys(value.clone(), env)?;
            for key in keys {
                let current = crate::property_value(value.clone(), &key, env)?;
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
                if matches!(new_element, Value::Undefined) {
                    delete_property(value.clone(), PropertyKey::String(key), env)?;
                } else {
                    create_data_property(
                        value.clone(),
                        PropertyKey::String(key),
                        new_element,
                        env,
                    )?;
                }
            }
        }
    }
    crate::call_function(
        reviver.clone(),
        holder.clone(),
        vec![
            Value::String(name.to_owned().into()),
            value,
            reviver_context(node, env),
        ],
        env,
        false,
    )
}

fn is_callable(value: &Value) -> bool {
    match value {
        Value::Function(_) => true,
        Value::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn is_object_like(value: &Value) -> bool {
    matches!(
        value,
        Value::Array(_)
            | Value::Object(_)
            | Value::Function(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::Proxy(_)
    )
}

fn is_array_object(value: &Value) -> Result<bool, RuntimeError> {
    match value {
        Value::Array(_) => Ok(true),
        Value::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(proxy),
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

fn object_child_node(node: &JsonNode, key: &str, current: &Value) -> JsonNode {
    if let JsonNodeChildren::Object(children) = &node.children {
        if let Some((_, child)) = children
            .iter()
            .rev()
            .find(|(child_key, _)| child_key.as_ref() == key)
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
            Property::enumerable(Value::String(source.clone().into())),
        );
    }
    Value::Object(context)
}

fn enumerable_own_string_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<String>, RuntimeError> {
    let keys = match value.clone() {
        Value::Proxy(proxy) => crate::proxy::proxy_own_keys(proxy, env)?,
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
    match value {
        Value::Proxy(proxy) => {
            let forward_key = key.clone();
            crate::proxy::proxy_get_own_property_descriptor(proxy, key, env, move |target, env| {
                crate::object::own_property_descriptor_key(target, &forward_key, env)
            })
        }
        value => crate::object::own_property_descriptor_key(value, key, env),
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
    match target {
        Value::Object(object) => match key {
            PropertyKey::String(key) => object.delete_own_property(&key),
            PropertyKey::Symbol(symbol) => object.delete_own_symbol_property(&symbol),
        },
        Value::Array(elements) => match key {
            PropertyKey::String(key) => match key.parse::<usize>() {
                Ok(index) => elements.delete_index(index),
                Err(_) => elements.delete_property(&key),
            },
            PropertyKey::Symbol(symbol) => elements.delete_own_symbol_property(&symbol),
        },
        Value::Function(function) => match key {
            PropertyKey::String(key) => crate::function_delete_own_property(&function, &key),
            PropertyKey::Symbol(symbol) => {
                crate::function_delete_own_symbol_property(&function, &symbol)
            }
        },
        Value::Map(map) => {
            delete_property(Value::Object(map.object()), key, env)?;
            true
        }
        Value::Set(set) => {
            delete_property(Value::Object(set.object()), key, env)?;
            true
        }
        Value::Proxy(proxy) => crate::proxy::proxy_delete_property(proxy, &key, env)?,
        Value::String(_)
        | Value::Number(_)
        | Value::BigInt(_)
        | Value::Boolean(_)
        | Value::Null
        | Value::Undefined => true,
    };
    Ok(())
}

pub(crate) fn parse_json_text(
    source: &str,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    JsonParser::new(source, env, JsonSourceMode::RuntimeWtf16)
        .parse::<false>()
        .map(|node| node.value)
}

pub(crate) fn parse_host_json_text(
    source: &str,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    JsonParser::new(source, env, JsonSourceMode::HostUtf8)
        .parse::<false>()
        .map(|node| node.value)
}

fn parse_json_node(
    source: &str,
    env: &crate::context::Context<'_>,
) -> Result<JsonNode, RuntimeError> {
    JsonParser::new(source, env, JsonSourceMode::RuntimeWtf16).parse::<true>()
}

#[derive(Clone, Copy)]
enum JsonSourceMode {
    RuntimeWtf16,
    HostUtf8,
}

#[derive(Debug, PartialEq, Eq)]
enum JsonStringScan {
    Direct {
        start: usize,
        end: usize,
    },
    /// Decode from `resume`, seeding the output with the source bytes between
    /// `content_start` and `resume`. Confirmed Host sentinels set both offsets
    /// to `content_start` so normalization covers the complete string.
    Decode {
        content_start: usize,
        resume: usize,
        potential_host_sentinel: bool,
    },
}

struct JsonParser<'a> {
    source: &'a str,
    cursor: usize,
    realm: &'a crate::function::Realm,
    stack_policy: &'a crate::stack_policy::StackPolicy,
    prototype: Option<ObjectRef>,
    source_mode: JsonSourceMode,
    nesting_depth: usize,
    object_depth: usize,
    sequences: Vec<Option<Rc<crate::value::layout::Layout>>>,
    /// Object keys seen so far, shared: records in a JSON array repeat the
    /// same keys, and one `Rc<str>` per distinct key saves an allocation per
    /// member -- and lets a read cache keyed by interned name serve every
    /// record. Bounded by `MAX_INTERNED_KEYS`.
    keys: crate::value::name_hash::NameSet<Rc<str>>,
}

/// Distinct keys a parse shares; a dictionary with more unique keys stops
/// growing the set rather than holding every key twice.
const MAX_INTERNED_KEYS: usize = 256;

impl<'a> JsonParser<'a> {
    fn new(
        source: &'a str,
        env: &'a crate::context::Context<'_>,
        source_mode: JsonSourceMode,
    ) -> Self {
        Self {
            source,
            cursor: 0,
            realm: env.realm(),
            stack_policy: &env.runtime.stack_policy,
            prototype: object_prototype(env),
            source_mode,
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
        match self.peek_byte() {
            Some(b'"') => self.string_node::<PRESERVE_METADATA>(),
            Some(b'[') => self.with_container_depth(|parser| parser.array::<PRESERVE_METADATA>()),
            Some(b'{') => self.with_container_depth(|parser| parser.object::<PRESERVE_METADATA>()),
            Some(b't') => self.literal::<PRESERVE_METADATA>("true", Value::Boolean(true)),
            Some(b'f') => self.literal::<PRESERVE_METADATA>("false", Value::Boolean(false)),
            Some(b'n') => self.literal::<PRESERVE_METADATA>("null", Value::Null),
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
                value: Value::Array(ArrayRef::new(self.realm, Vec::new())),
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
            value: Value::Array(ArrayRef::new(self.realm, values)),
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
                value: Value::Object(properties.finish(self.prototype.clone())),
                source: None,
                children: children
                    .map(JsonNodeChildren::Object)
                    .unwrap_or(JsonNodeChildren::None),
            });
        }

        loop {
            self.skip_whitespace();
            if self.peek_byte() != Some(b'"') {
                return Err(self.syntax_error());
            }
            let key = self.string_rc()?;
            self.skip_whitespace();
            self.expect_byte(b':')?;
            let child = self.value::<PRESERVE_METADATA>()?;
            if let Some(children) = children.as_mut() {
                properties.insert(key.clone(), child.value.clone());
                children.push((key, child));
            } else {
                properties.insert(key, child.value);
            }
            self.skip_whitespace();
            if self.consume_byte(b'}') {
                break;
            }
            self.expect_byte(b',')?;
        }
        Ok(JsonNode {
            value: Value::Object(properties.finish(self.prototype.clone())),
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
            value: Value::String(value),
            source: PRESERVE_METADATA.then(|| self.source[start..self.cursor].to_owned()),
            children: JsonNodeChildren::None,
        })
    }

    fn string_rc(&mut self) -> Result<Rc<str>, RuntimeError> {
        match self.scan_string()? {
            JsonStringScan::Direct { start, end } => {
                let text = &self.source[start..end];
                let value = match self.keys.get(text) {
                    Some(key) => Rc::clone(key),
                    None => {
                        let key: Rc<str> = Rc::from(text);
                        if self.keys.len() < MAX_INTERNED_KEYS {
                            self.keys.insert(Rc::clone(&key));
                        }
                        key
                    }
                };
                self.cursor = end + 1;
                Ok(value)
            }
            JsonStringScan::Decode {
                content_start,
                resume,
                potential_host_sentinel,
            } => self
                .decode_string(content_start, resume, potential_host_sentinel)
                .map(Rc::from),
        }
    }

    fn string_value_rc(&mut self) -> Result<crate::JsString, RuntimeError> {
        match self.scan_string()? {
            JsonStringScan::Direct { start, end } => {
                let value = crate::JsString::from(self.source[start..end].to_owned());
                self.cursor = end + 1;
                Ok(value)
            }
            JsonStringScan::Decode {
                content_start,
                resume,
                potential_host_sentinel,
            } => self
                .decode_string(content_start, resume, potential_host_sentinel)
                .map(crate::JsString::from),
        }
    }

    /// Scans to the first byte that requires decoding without changing the
    /// cursor. UTF-8 continuation bytes cannot alias JSON's ASCII quote,
    /// backslash, or control bytes, so a byte scan is sufficient except for
    /// the runtime's narrow Host UTF-8 sentinel-overlap range.
    fn scan_string(&mut self) -> Result<JsonStringScan, RuntimeError> {
        self.expect_byte(b'"')?;
        let bytes = self.source.as_bytes();
        let content_start = self.cursor;
        let check_host_sentinel = matches!(self.source_mode, JsonSourceMode::HostUtf8);
        let mut possible_host_sentinel = false;
        for (index, byte) in bytes.iter().copied().enumerate().skip(content_start) {
            if check_host_sentinel && byte == 0xf3 && bytes.get(index + 1).copied() == Some(0xb0) {
                possible_host_sentinel = true;
            }

            match byte {
                b'"' => {
                    if possible_host_sentinel {
                        let contains_sentinel = self.source[content_start..index]
                            .chars()
                            .any(|ch| crate::string::surrogate_escape_code_unit(ch).is_some());
                        if contains_sentinel {
                            return Ok(JsonStringScan::Decode {
                                content_start,
                                resume: content_start,
                                potential_host_sentinel: true,
                            });
                        }
                        return Ok(JsonStringScan::Direct {
                            start: content_start,
                            end: index,
                        });
                    }
                    return Ok(JsonStringScan::Direct {
                        start: content_start,
                        end: index,
                    });
                }
                b'\\' => {
                    let contains_sentinel = possible_host_sentinel
                        && self.source[content_start..index]
                            .chars()
                            .any(|ch| crate::string::surrogate_escape_code_unit(ch).is_some());
                    return Ok(JsonStringScan::Decode {
                        content_start,
                        resume: if contains_sentinel {
                            content_start
                        } else {
                            index
                        },
                        potential_host_sentinel: contains_sentinel,
                    });
                }
                0x00..=0x1f => {
                    return Ok(JsonStringScan::Decode {
                        content_start,
                        resume: index,
                        potential_host_sentinel: false,
                    });
                }
                _ => {}
            }
        }
        Ok(JsonStringScan::Decode {
            content_start,
            resume: bytes.len(),
            potential_host_sentinel: false,
        })
    }

    fn decode_string(
        &mut self,
        content_start: usize,
        resume: usize,
        potential_host_sentinel: bool,
    ) -> Result<String, RuntimeError> {
        debug_assert!(!potential_host_sentinel || resume == content_start);
        let output = self.source[content_start..resume].to_owned();
        self.cursor = resume;
        self.string_tail(output)
    }

    fn string_tail(&mut self, mut output: String) -> Result<String, RuntimeError> {
        loop {
            let Some(ch) = self.next_char() else {
                return Err(self.syntax_error());
            };
            match ch {
                '"' => return Ok(output),
                '\\' => crate::string::push_code_unit(&mut output, self.escape()?),
                ch if ch <= '\u{1f}' => return Err(self.syntax_error()),
                ch => match self.source_mode {
                    JsonSourceMode::RuntimeWtf16 => crate::string::push_js_char(&mut output, ch),
                    JsonSourceMode::HostUtf8 => {
                        crate::string::push_code_point(&mut output, ch as u32);
                    }
                },
            }
        }
    }

    fn escape(&mut self) -> Result<u16, RuntimeError> {
        let Some(ch) = self.next_char() else {
            return Err(self.syntax_error());
        };
        match ch {
            '"' | '\\' | '/' => Ok(ch as u16),
            'b' => Ok(0x08),
            'f' => Ok(0x0c),
            'n' => Ok(u16::from(b'\n')),
            'r' => Ok(u16::from(b'\r')),
            't' => Ok(u16::from(b'\t')),
            'u' => self.unicode_escape(),
            _ => Err(self.syntax_error()),
        }
    }

    fn unicode_escape(&mut self) -> Result<u16, RuntimeError> {
        let mut value = 0u16;
        for _ in 0..4 {
            let Some(ch) = self.next_char() else {
                return Err(self.syntax_error());
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(self.syntax_error());
            };
            value = value * 16 + digit as u16;
        }
        Ok(value)
    }

    fn number<const PRESERVE_METADATA: bool>(&mut self) -> Result<JsonNode, RuntimeError> {
        let start = self.cursor;
        self.consume_byte(b'-');
        match self.peek_byte() {
            Some(b'0') => {
                self.advance_ascii();
                if matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                    return Err(self.syntax_error());
                }
            }
            Some(b'1'..=b'9') => {
                self.advance_ascii();
                while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                    self.advance_ascii();
                }
            }
            _ => return Err(self.syntax_error()),
        }

        if self.consume_byte(b'.') {
            if !matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                return Err(self.syntax_error());
            }
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                self.advance_ascii();
            }
        }

        if matches!(self.peek_byte(), Some(b'e' | b'E')) {
            self.advance_ascii();
            if matches!(self.peek_byte(), Some(b'+' | b'-')) {
                self.advance_ascii();
            }
            if !matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                return Err(self.syntax_error());
            }
            while matches!(self.peek_byte(), Some(b'0'..=b'9')) {
                self.advance_ascii();
            }
        }

        let source = &self.source[start..self.cursor];
        let value = source.parse::<f64>().map_err(|_| self.syntax_error())?;
        Ok(JsonNode {
            value: Value::Number(value),
            source: PRESERVE_METADATA.then(|| source.to_owned()),
            children: JsonNodeChildren::None,
        })
    }

    fn literal<const PRESERVE_METADATA: bool>(
        &mut self,
        literal: &str,
        value: Value,
    ) -> Result<JsonNode, RuntimeError> {
        if self.source[self.cursor..].starts_with(literal) {
            self.cursor += literal.len();
            Ok(JsonNode {
                value,
                source: PRESERVE_METADATA.then(|| literal.to_owned()),
                children: JsonNodeChildren::None,
            })
        } else {
            Err(self.syntax_error())
        }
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
        if self.peek_byte() == Some(expected) {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    fn advance_ascii(&mut self) {
        debug_assert!(self.peek_byte().is_some_and(|byte| byte.is_ascii()));
        self.cursor += 1;
    }

    /// JSON's structural syntax and number grammar are ASCII. Keeping those
    /// scans in bytes avoids repeatedly constructing a UTF-8 character
    /// iterator, while string decoding below remains Unicode-aware.
    #[inline(always)]
    fn skip_whitespace(&mut self) {
        while matches!(self.peek_byte(), Some(b'\t' | b'\n' | b'\r' | b' ')) {
            self.advance_ascii();
        }
    }

    #[inline(always)]
    fn peek_byte(&self) -> Option<u8> {
        self.source.as_bytes().get(self.cursor).copied()
    }

    fn next_char(&mut self) -> Option<char> {
        let byte = self.peek_byte()?;
        if byte.is_ascii() {
            self.cursor += 1;
            return Some(char::from(byte));
        }
        let ch = self.source[self.cursor..].chars().next()?;
        self.cursor += ch.len_utf8();
        Some(ch)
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

    fn scan(source: &str, mode: JsonSourceMode) -> JsonStringScan {
        let mut root = test_root();
        let env = root.context();
        JsonParser::new(source, &env, mode)
            .scan_string()
            .expect("test source starts with a quote")
    }

    #[test]
    fn unescaped_string_fast_path_accepts_direct_runtime_content() {
        let ascii = r#""plain ASCII""#;
        assert_eq!(
            scan(ascii, JsonSourceMode::HostUtf8),
            JsonStringScan::Direct {
                start: 1,
                end: ascii.len() - 1
            }
        );
        let unicode = r#""文😀""#;
        assert_eq!(
            scan(unicode, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Direct {
                start: 1,
                end: unicode.len() - 1
            }
        );

        let sentinel = crate::string::char_from_code_unit(0xD800);
        let source = format!("\"{sentinel}\"");
        assert_eq!(
            scan(&source, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Direct {
                start: 1,
                end: source.len() - 1
            }
        );

        // U+F0800 shares the two-byte candidate prefix but is outside the
        // runtime sentinel range, so the rare character check returns Direct.
        let host_non_sentinel = "\"\u{F0800}\"";
        assert_eq!(
            scan(host_non_sentinel, JsonSourceMode::HostUtf8),
            JsonStringScan::Direct {
                start: 1,
                end: host_non_sentinel.len() - 1
            }
        );
    }

    #[test]
    fn unescaped_string_fast_path_defers_to_the_existing_decoder() {
        let escaped = r#""line\nfeed""#;
        assert_eq!(
            scan(escaped, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Decode {
                content_start: 1,
                resume: escaped.find('\\').unwrap(),
                potential_host_sentinel: false
            }
        );
        let control = "\"bad\u{0001}\"";
        assert_eq!(
            scan(control, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Decode {
                content_start: 1,
                resume: control.find('\u{0001}').unwrap(),
                potential_host_sentinel: false
            }
        );
        let unterminated = "\"unterminated";
        assert_eq!(
            scan(unterminated, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Decode {
                content_start: 1,
                resume: unterminated.len(),
                potential_host_sentinel: false
            }
        );
        let host_sentinel = "\"\u{F0000}\"";
        assert_eq!(
            scan(host_sentinel, JsonSourceMode::HostUtf8),
            JsonStringScan::Decode {
                content_start: 1,
                resume: 1,
                potential_host_sentinel: true
            }
        );
    }

    #[test]
    fn string_decoder_resumes_at_tail_errors_without_rescanning_prefix() {
        let mut root = test_root();
        let env = root.context();
        let trailing_escape = "\"long scanned prefix\\";
        let mut parser = JsonParser::new(trailing_escape, &env, JsonSourceMode::RuntimeWtf16);
        assert!(parser.string_value_rc().is_err());
        assert_eq!(parser.cursor, trailing_escape.len());

        let unterminated = format!("\"{}", "x".repeat(4096));
        assert_eq!(
            scan(&unterminated, JsonSourceMode::RuntimeWtf16),
            JsonStringScan::Decode {
                content_start: 1,
                resume: unterminated.len(),
                potential_host_sentinel: false
            }
        );
        let mut parser = JsonParser::new(&unterminated, &env, JsonSourceMode::RuntimeWtf16);
        assert!(parser.string_value_rc().is_err());
        assert_eq!(parser.cursor, unterminated.len());
    }

    #[test]
    fn unescaped_string_fast_path_preserves_parsed_keys_and_values() {
        let mut root = test_root();
        let env = root.context();
        let value =
            parse_json_text(r#"{"文😀":"plain value"}"#, &env).expect("unescaped object parses");
        let Value::Object(value) = value else {
            panic!("object expected");
        };
        assert_eq!(
            value.get("文😀"),
            Some(Value::String(crate::JsString::from("plain value")))
        );
    }

    #[test]
    fn ascii_syntax_scanning_never_steps_into_utf8_content() {
        let mut root = test_root();
        let env = root.context();
        assert!(parse_json_text(r#" { "文" : [ 12, "😀" ] } "#, &env).is_ok());

        let mut parser = JsonParser::new("12文", &env, JsonSourceMode::RuntimeWtf16);
        assert!(parser.value::<false>().is_ok());
        assert_eq!(parser.cursor, 2);
        assert!(parser.source.is_char_boundary(parser.cursor));
    }

    #[test]
    fn metadata_is_retained_only_for_the_reviver_parse_mode() {
        let source = r#"{"items":[1,"x",true,null]}"#;
        let mut root = test_root();
        let env = root.context();

        let plain = JsonParser::new(source, &env, JsonSourceMode::RuntimeWtf16)
            .parse::<false>()
            .unwrap();
        assert!(matches!(plain.children, JsonNodeChildren::None));

        let reviver = JsonParser::new(source, &env, JsonSourceMode::RuntimeWtf16)
            .parse::<true>()
            .unwrap();
        let JsonNodeChildren::Object(properties) = &reviver.children else {
            panic!("reviver mode must retain object children");
        };
        let JsonNodeChildren::Array(items) = &properties[0].1.children else {
            panic!("reviver mode must retain array children");
        };
        assert_eq!(items[0].source.as_deref(), Some("1"));
        assert_eq!(items[1].source.as_deref(), Some("\"x\""));
        assert_eq!(items[2].source.as_deref(), Some("true"));
        assert_eq!(items[3].source.as_deref(), Some("null"));
    }

    #[test]
    fn distinguishes_host_utf8_json_from_runtime_wtf16_json() {
        let mut root = test_root();
        let env = root.context();
        let host = parse_host_json_text("\"\u{F0000}\"", &env).expect("host JSON parses");
        let Value::String(host) = host else {
            panic!("host JSON string expected");
        };
        assert_eq!(
            crate::string::string_code_units(&host),
            vec![0xDB80, 0xDC00]
        );

        let high = crate::string::char_from_code_unit(0xDB80);
        let low = crate::string::char_from_code_unit(0xDC00);
        let lone = crate::string::char_from_code_unit(0xD800);
        let source = format!("\"{high}{low}{lone}\"");
        let runtime = parse_json_text(&source, &env).expect("runtime JSON parses");
        let Value::String(runtime) = runtime else {
            panic!("runtime JSON string expected");
        };
        assert_eq!(
            crate::string::string_code_units(&runtime),
            vec![0xDB80, 0xDC00, 0xD800]
        );
    }
}
