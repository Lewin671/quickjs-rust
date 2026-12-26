//! Cold, immutable class-definition payloads carried by `Op::NewClass`.
//!
//! These describe a class body once at compile time; evaluation reads them
//! through `Rc<Bytecode>` handles. They live apart from the opcode set so the
//! instruction module stays reviewable.

use std::rc::Rc;

use qjs_ast::FunctionParams;

use crate::JsString;

use crate::bytecode::ir::Bytecode;

/// Cold, immutable payload used when evaluating a class definition.
#[derive(Clone, Debug)]
pub(crate) struct ClassDefinition {
    pub(in crate::bytecode) name: Option<String>,
    pub(in crate::bytecode) name_slot: Option<usize>,
    pub(in crate::bytecode) constructor: ClassConstructorDef,
    /// Class elements (methods, accessors, and fields) in source order.
    pub(in crate::bytecode) elements: Vec<ClassElementDef>,
    /// Private elements (fields, methods, accessors) in source order. These are
    /// not ordinary properties; they install into per-object private storage
    /// keyed by fresh per-evaluation private-name identities.
    pub(in crate::bytecode) private_elements: Vec<ClassPrivateElementDef>,
    /// Whether the class has an `extends` heritage clause. When set, the
    /// heritage value was pushed onto the stack before this op.
    pub(in crate::bytecode) has_heritage: bool,
}

/// Compiled definition of a class constructor.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ClassConstructorDef {
    pub(in crate::bytecode) name: Option<JsString>,
    pub(in crate::bytecode) params: FunctionParams,
    pub(in crate::bytecode) local_names: Vec<String>,
    pub(in crate::bytecode) lexical_captures: Vec<(String, usize)>,
    pub(in crate::bytecode) bytecode: Rc<Bytecode>,
}

/// Whether a class member key is a literal name or a computed expression.
#[derive(Clone, Debug)]
pub(in crate::bytecode) enum ClassMemberKeyDef {
    /// A statically known string key.
    Literal(JsString),
    /// A computed key evaluated by `NewClass` in class-element order.
    Computed,
}

/// The kind of a class method member.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::bytecode) enum ClassMethodKind {
    Method,
    Getter,
    Setter,
}

/// A class element in source order: a method/accessor or a field. Both kinds
/// may carry a computed key evaluated by `NewClass`.
#[derive(Clone, Debug)]
pub(in crate::bytecode) enum ClassElementDef {
    Method(ClassMethodDef),
    Field(ClassFieldDef),
    /// A private field/method/accessor placeholder kept in source order so
    /// instance initialization can interleave private and public elements.
    Private(ClassPrivateElementDef),
    /// A `static { ... }` initialization block, run at class definition with
    /// `this` = the constructor, in source order with static fields.
    StaticBlock(ClassStaticBlockDef),
}

/// Compiled `static { ... }` block: a parameterless thunk whose body runs with
/// `this` = the constructor (its home object is the constructor too, so
/// `super.x` resolves against the constructor's prototype).
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ClassStaticBlockDef {
    pub(in crate::bytecode) local_names: Vec<String>,
    pub(in crate::bytecode) lexical_captures: Vec<(String, usize)>,
    pub(in crate::bytecode) bytecode: Rc<Bytecode>,
}

/// A private class element in source order. Private names are keyed by source
/// text (`name`, without the `#`); a fresh identity is minted at class
/// evaluation. Accessor halves for the same name merge into one binding.
#[derive(Clone, Debug)]
pub(in crate::bytecode) enum ClassPrivateElementDef {
    /// A private field. The initializer thunk runs at construction (instance)
    /// or class definition (static); `None` installs `undefined`.
    Field {
        name: String,
        is_static: bool,
        initializer: Option<ClassFieldInitializerDef>,
    },
    /// A private method shared by all instances/the constructor.
    Method {
        name: String,
        is_static: bool,
        def: ClassMethodDef,
    },
    /// A private getter half.
    Getter {
        name: String,
        is_static: bool,
        def: ClassMethodDef,
    },
    /// A private setter half.
    Setter {
        name: String,
        is_static: bool,
        def: ClassMethodDef,
    },
}

/// Compiled definition of a class method or accessor.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ClassMethodDef {
    pub(in crate::bytecode) key: ClassMemberKeyDef,
    pub(in crate::bytecode) method_kind: ClassMethodKind,
    pub(in crate::bytecode) is_static: bool,
    /// Function `name`, when statically known. Computed keys derive the name
    /// from the evaluated key at runtime.
    pub(in crate::bytecode) name: Option<JsString>,
    pub(in crate::bytecode) params: FunctionParams,
    pub(in crate::bytecode) local_names: Vec<String>,
    pub(in crate::bytecode) lexical_captures: Vec<(String, usize)>,
    pub(in crate::bytecode) bytecode: Rc<Bytecode>,
    pub(in crate::bytecode) source_text: Option<JsString>,
    /// Whether the method is a generator method (`*m() {}`).
    pub(in crate::bytecode) is_generator: bool,
    /// Whether the method is an async method (`async m() {}`).
    pub(in crate::bytecode) is_async: bool,
}

/// Compiled definition of a public class field. The initializer is compiled
/// as a thunk evaluated with `this` bound (the instance for an instance field,
/// the constructor for a static field); `None` installs `undefined`.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ClassFieldDef {
    pub(in crate::bytecode) key: ClassMemberKeyDef,
    pub(in crate::bytecode) is_static: bool,
    pub(in crate::bytecode) initializer: Option<ClassFieldInitializerDef>,
}

/// Compiled field initializer thunk: a parameterless function body returning
/// the field value.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ClassFieldInitializerDef {
    pub(in crate::bytecode) local_names: Vec<String>,
    pub(in crate::bytecode) lexical_captures: Vec<(String, usize)>,
    pub(in crate::bytecode) bytecode: Rc<Bytecode>,
}

impl ClassPrivateElementDef {
    fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::Field { initializer, .. } => {
                if let Some(init) = initializer {
                    visitor.visit_bytecode(&init.bytecode);
                }
            }
            Self::Method { def, .. } | Self::Getter { def, .. } | Self::Setter { def, .. } => {
                visitor.visit_bytecode(&def.bytecode);
            }
        }
    }
}

type LexicalCaptureEntry = (String, usize);

impl ClassDefinition {
    /// Returns `true` if any constructor, method, field initializer, static
    /// block, or private element of this class captures `parent_slot`.
    pub(in crate::bytecode) fn captures_parent_slot(&self, parent_slot: usize) -> bool {
        let has_slot = |captures: &[LexicalCaptureEntry]| {
            captures.iter().any(|(_, slot)| *slot == parent_slot)
        };
        if has_slot(&self.constructor.lexical_captures) {
            return true;
        }
        for element in &self.elements {
            match element {
                ClassElementDef::Method(def) if has_slot(&def.lexical_captures) => return true,
                ClassElementDef::Field(field)
                    if field
                        .initializer
                        .as_ref()
                        .is_some_and(|init| has_slot(&init.lexical_captures)) =>
                {
                    return true;
                }
                ClassElementDef::StaticBlock(block) if has_slot(&block.lexical_captures) => {
                    return true;
                }
                ClassElementDef::Private(private) => match private {
                    ClassPrivateElementDef::Field { initializer, .. }
                        if initializer
                            .as_ref()
                            .is_some_and(|init| has_slot(&init.lexical_captures)) =>
                    {
                        return true;
                    }
                    ClassPrivateElementDef::Method { def, .. }
                    | ClassPrivateElementDef::Getter { def, .. }
                    | ClassPrivateElementDef::Setter { def, .. }
                        if has_slot(&def.lexical_captures) =>
                    {
                        return true;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        false
    }

    /// Visits each nested `Bytecode` (and its lexical capture list) once with
    /// unique ownership (`strong_count == 1`).
    ///
    /// Private elements appear in lockstep in both `elements` and
    /// `private_elements`, which temporarily gives their `Rc<Bytecode>` handles
    /// a refcount of 2. Clearing `private_elements` before walking `elements`
    /// restores unique ownership so callers can mutate every child in place
    /// via `Rc::get_mut` without cloning any `Bytecode`, then rebuilds
    /// `private_elements` from the updated private entries.
    #[inline(never)]
    pub(in crate::bytecode) fn visit_child_bytecodes_mut(
        &mut self,
        visit: &mut dyn FnMut(&mut Rc<Bytecode>, &[LexicalCaptureEntry]),
    ) {
        visit(
            &mut self.constructor.bytecode,
            &self.constructor.lexical_captures,
        );
        let had_private = !self.private_elements.is_empty();
        if had_private {
            self.private_elements.clear();
        }
        for element in &mut self.elements {
            match element {
                ClassElementDef::Method(def) => {
                    visit(&mut def.bytecode, &def.lexical_captures);
                }
                ClassElementDef::Field(field) => {
                    if let Some(init) = &mut field.initializer {
                        visit(&mut init.bytecode, &init.lexical_captures);
                    }
                }
                ClassElementDef::StaticBlock(block) => {
                    visit(&mut block.bytecode, &block.lexical_captures);
                }
                ClassElementDef::Private(private) => {
                    match private {
                        ClassPrivateElementDef::Field { initializer, .. } => {
                            if let Some(init) = initializer {
                                visit(&mut init.bytecode, &init.lexical_captures);
                            }
                        }
                        ClassPrivateElementDef::Method { def, .. }
                        | ClassPrivateElementDef::Getter { def, .. }
                        | ClassPrivateElementDef::Setter { def, .. } => {
                            visit(&mut def.bytecode, &def.lexical_captures);
                        }
                    }
                    if had_private {
                        self.private_elements.push(private.clone());
                    }
                }
            }
        }
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_bytecode(&self.constructor.bytecode);
        for element in &self.elements {
            match element {
                ClassElementDef::Method(def) => visitor.visit_bytecode(&def.bytecode),
                ClassElementDef::Field(field) => {
                    if let Some(init) = &field.initializer {
                        visitor.visit_bytecode(&init.bytecode);
                    }
                }
                ClassElementDef::Private(private) => private.visit_gc_edges(visitor),
                ClassElementDef::StaticBlock(block) => visitor.visit_bytecode(&block.bytecode),
            }
        }
        for private in &self.private_elements {
            private.visit_gc_edges(visitor);
        }
    }
}
