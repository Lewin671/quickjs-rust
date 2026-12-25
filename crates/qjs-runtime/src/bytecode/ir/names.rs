use crate::bytecode::ir::{ClassDefinition, ClassElementDef, ClassPrivateElementDef};

pub(in crate::bytecode) fn extend_class_global_names<'a>(
    definition: &'a ClassDefinition,
    names: &mut Vec<&'a str>,
) {
    names.extend(
        definition
            .constructor
            .bytecode
            .global_names()
            .iter()
            .map(String::as_str),
    );
    for element in &definition.elements {
        match element {
            ClassElementDef::Method(method) => {
                names.extend(method.bytecode.global_names().iter().map(String::as_str));
            }
            ClassElementDef::Field(field) => {
                if let Some(initializer) = &field.initializer {
                    names.extend(
                        initializer
                            .bytecode
                            .global_names()
                            .iter()
                            .map(String::as_str),
                    );
                }
            }
            ClassElementDef::Private(element) => {
                extend_private_class_element_global_names(element, names);
            }
            ClassElementDef::StaticBlock(block) => {
                names.extend(block.bytecode.global_names().iter().map(String::as_str));
            }
        }
    }
    for element in &definition.private_elements {
        extend_private_class_element_global_names(element, names);
    }
}

fn extend_private_class_element_global_names<'a>(
    element: &'a ClassPrivateElementDef,
    names: &mut Vec<&'a str>,
) {
    match element {
        ClassPrivateElementDef::Field { initializer, .. } => {
            if let Some(initializer) = initializer {
                names.extend(
                    initializer
                        .bytecode
                        .global_names()
                        .iter()
                        .map(String::as_str),
                );
            }
        }
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => {
            names.extend(def.bytecode.global_names().iter().map(String::as_str));
        }
    }
}

pub(in crate::bytecode) fn extend_class_nested_closure_names<'a>(
    definition: &'a ClassDefinition,
    global_names: &mut Vec<&'a str>,
    written_names: &mut Vec<&'a str>,
) {
    global_names.extend(
        definition
            .constructor
            .bytecode
            .closure_referenced_global_names_ref()
            .iter()
            .map(String::as_str),
    );
    written_names.extend(
        definition
            .constructor
            .bytecode
            .closure_written_binding_names_ref()
            .iter()
            .map(String::as_str),
    );
    for element in &definition.elements {
        match element {
            ClassElementDef::Method(def) => {
                global_names.extend(
                    def.bytecode
                        .closure_referenced_global_names_ref()
                        .iter()
                        .map(String::as_str),
                );
                written_names.extend(
                    def.bytecode
                        .closure_written_binding_names_ref()
                        .iter()
                        .map(String::as_str),
                );
            }
            ClassElementDef::Field(def) => {
                if let Some(initializer) = &def.initializer {
                    global_names.extend(
                        initializer
                            .bytecode
                            .closure_referenced_global_names_ref()
                            .iter()
                            .map(String::as_str),
                    );
                    written_names.extend(
                        initializer
                            .bytecode
                            .closure_written_binding_names_ref()
                            .iter()
                            .map(String::as_str),
                    );
                }
            }
            ClassElementDef::Private(def) => {
                extend_private_class_nested_closure_names(def, global_names, written_names);
            }
            ClassElementDef::StaticBlock(def) => {
                global_names.extend(
                    def.bytecode
                        .closure_referenced_global_names_ref()
                        .iter()
                        .map(String::as_str),
                );
                written_names.extend(
                    def.bytecode
                        .closure_written_binding_names_ref()
                        .iter()
                        .map(String::as_str),
                );
            }
        }
    }
}

fn extend_private_class_nested_closure_names<'a>(
    element: &'a ClassPrivateElementDef,
    global_names: &mut Vec<&'a str>,
    written_names: &mut Vec<&'a str>,
) {
    match element {
        ClassPrivateElementDef::Field { initializer, .. } => {
            if let Some(initializer) = initializer {
                global_names.extend(
                    initializer
                        .bytecode
                        .closure_referenced_global_names_ref()
                        .iter()
                        .map(String::as_str),
                );
                written_names.extend(
                    initializer
                        .bytecode
                        .closure_written_binding_names_ref()
                        .iter()
                        .map(String::as_str),
                );
            }
        }
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => {
            global_names.extend(
                def.bytecode
                    .closure_referenced_global_names_ref()
                    .iter()
                    .map(String::as_str),
            );
            written_names.extend(
                def.bytecode
                    .closure_written_binding_names_ref()
                    .iter()
                    .map(String::as_str),
            );
        }
    }
}
