use std::collections::HashMap;

use crate::{GLOBAL_THIS_BINDING, ObjectRef, Property, RuntimeError, Value};

pub(crate) fn native_gc(env: &mut crate::context::Context<'_>) -> Result<Value, RuntimeError> {
    env.runtime.group.collect_garbage_from_js();
    Ok(Value::undefined())
}

#[cold]
pub(crate) fn native_create_realm(
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let atoms = env.realm().atoms().clone();
    let global_object = ObjectRef::new_ordered(Vec::new(), &atoms);
    let global = Value::object(global_object.clone());
    let mut values = HashMap::new();
    values.insert(GLOBAL_THIS_BINDING.to_owned(), global.clone());
    values.insert("undefined".to_owned(), Value::undefined());
    let new_realm = crate::context::new_realm_sharing_atoms(values, atoms);

    let mut activation = crate::context::ActivationContext::new(
        crate::context::CreationContext::root(new_realm.clone()),
        crate::context::ExecutionMode::Script,
    );
    {
        let mut new_ctx = crate::context::Context {
            runtime: env.runtime,
            activation: (&mut activation).into(),
            native: None,
        };
        crate::initialize_builtins(&mut new_ctx, &global);
        crate::global::install_test262_host(&mut new_ctx, &global);
    }

    let obj_262 = ObjectRef::with_ordered_prototype(
        Vec::new(),
        new_realm.object_prototype(),
        new_realm.atoms(),
    );
    obj_262.define_property("global".to_owned(), Property::enumerable(global.clone()));
    for (prop, host_key) in [
        ("IsHTMLDDA", "__quickjsRustIsHTMLDDA"),
        ("detachArrayBuffer", "__quickjsRustDetachArrayBuffer"),
        ("evalScript", "__quickjsRustEvalScript"),
        ("createRealm", "__quickjsRustCreateRealm"),
        ("gc", "__quickjsRustGc"),
    ] {
        if let Some(value) = new_realm.get_value(host_key) {
            obj_262.define_property(prop.to_owned(), Property::enumerable(value));
        }
    }
    #[cfg(feature = "agents")]
    if env.agent_context().is_some() {
        let agent = ObjectRef::with_ordered_prototype(
            Vec::new(),
            new_realm.object_prototype(),
            new_realm.atoms(),
        );
        for (prop, host_key) in [
            ("start", "__quickjsRustAgentStart"),
            ("broadcast", "__quickjsRustAgentBroadcast"),
            ("getReport", "__quickjsRustAgentGetReport"),
            ("report", "__quickjsRustAgentReport"),
            ("sleep", "__quickjsRustAgentSleep"),
            ("monotonicNow", "__quickjsRustAgentMonotonicNow"),
            ("receiveBroadcast", "__quickjsRustAgentReceiveBroadcast"),
            ("leaving", "__quickjsRustAgentLeaving"),
        ] {
            if let Some(value) = new_realm.get_value(host_key) {
                agent.define_property(prop.to_owned(), Property::enumerable(value));
            }
        }
        obj_262.define_property(
            "agent".to_owned(),
            Property::enumerable(Value::object(agent)),
        );
    }

    let value_262 = Value::object(obj_262);
    new_realm.insert_value("$262".to_owned(), value_262.clone());
    global_object.define_non_enumerable("$262".to_owned(), value_262.clone());
    Ok(value_262)
}

#[cold]
pub(crate) fn native_assert_native_function(
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let Some(value) = argument_values.first() else {
        return Ok(Value::boolean(false));
    };
    let Ok(crate::ValueOwned::String(source)) =
        (crate::function::native_function_prototype_to_string(value.clone()))
            .map(crate::Value::into_owned)
    else {
        return Ok(Value::boolean(false));
    };
    let Ok(source) = source.to_utf8_strict() else {
        return Ok(Value::boolean(false));
    };
    Ok(Value::boolean(is_native_function_source(&source)))
}

fn is_native_function_source(source: &str) -> bool {
    let mut parser = NativeFunctionSourceParser::new(source);
    parser.consume_native_function() && parser.is_done()
}

struct NativeFunctionSourceParser<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> NativeFunctionSourceParser<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, pos: 0 }
    }

    fn consume_native_function(&mut self) -> bool {
        self.skip_ascii_whitespace();
        if !self.consume_word("function") {
            return false;
        }
        self.skip_ascii_whitespace();
        let checkpoint = self.pos;
        if self.consume_word("get") || self.consume_word("set") {
            self.skip_ascii_whitespace();
        } else {
            self.pos = checkpoint;
        }
        let checkpoint = self.pos;
        if !self.consume_identifier() && !self.consume_computed_name() {
            self.pos = checkpoint;
        }
        self.skip_ascii_whitespace();
        self.consume_char('(')
            && self.consume_char(')')
            && self.consume_char('{')
            && self.consume_char('[')
            && self.consume_word("native")
            && self.consume_word("code")
            && self.consume_char(']')
            && self.consume_char('}')
    }

    fn is_done(&mut self) -> bool {
        self.skip_ascii_whitespace();
        self.pos == self.source.len()
    }

    fn skip_ascii_whitespace(&mut self) {
        while let Some(byte) = self.peek_byte() {
            if !byte.is_ascii_whitespace() {
                break;
            }
            self.pos += 1;
        }
    }

    fn consume_word(&mut self, word: &str) -> bool {
        self.skip_ascii_whitespace();
        let end = self.pos + word.len();
        if self.source.get(self.pos..end) != Some(word) {
            return false;
        }
        if self
            .source
            .as_bytes()
            .get(end)
            .is_some_and(|byte| is_ascii_identifier_continue(*byte))
        {
            return false;
        }
        self.pos = end;
        true
    }

    fn consume_identifier(&mut self) -> bool {
        self.skip_ascii_whitespace();
        let Some(first) = self.peek_byte() else {
            return false;
        };
        if !is_ascii_identifier_start(first) {
            return false;
        }
        self.pos += 1;
        while let Some(byte) = self.peek_byte() {
            if !is_ascii_identifier_continue(byte) {
                break;
            }
            self.pos += 1;
        }
        true
    }

    fn consume_computed_name(&mut self) -> bool {
        self.skip_ascii_whitespace();
        if !self.consume_char('[') {
            return false;
        }
        let mut depth = 1usize;
        while let Some(byte) = self.peek_byte() {
            self.pos += 1;
            match byte {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn consume_char(&mut self, expected: char) -> bool {
        self.skip_ascii_whitespace();
        if self.source[self.pos..].starts_with(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.source.as_bytes().get(self.pos).copied()
    }
}

fn is_ascii_identifier_start(byte: u8) -> bool {
    byte == b'_' || byte == b'$' || byte.is_ascii_alphabetic()
}

fn is_ascii_identifier_continue(byte: u8) -> bool {
    is_ascii_identifier_start(byte) || byte.is_ascii_digit()
}
