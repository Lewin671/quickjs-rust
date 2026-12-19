//! Iterative teardown for deeply nested AST expression and statement trees.
//!
//! Left-associative binary, member, and call chains are parsed iteratively
//! without depth limits (`"1" + " + 1".repeat(50000)`), so recursive default
//! drop glue would overflow the native stack when releasing the AST. Leaf nodes
//! return immediately without heap allocation; compound nodes drain onto an
//! explicit heap worklist.

use crate::class::{ClassBody, ClassElement, ClassMemberKey};
use crate::expression::{
    ArrayElement, AssignmentTarget, AssignmentTargetPropertyKey, CallArgument, Expr,
    FunctionParams, MemberProperty, ObjectPropertyKey,
};
use crate::span::Span;
use crate::statement::{
    BindingPattern, DefaultExport, ExportDecl, ForInLeft, ForInit, ModuleDecl,
    ObjectBindingPropertyKey, Stmt, VarDeclarator,
};

enum Work {
    Expr(Expr),
    Stmt(Box<Stmt>),
    Target(AssignmentTarget),
    Pattern(BindingPattern),
}

#[inline(always)]
const fn empty_expr() -> Expr {
    Expr::This {
        span: Span::new(0, 0),
    }
}

#[inline(always)]
fn is_leaf_expr(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Literal(_)
            | Expr::Identifier { .. }
            | Expr::This { .. }
            | Expr::Super { .. }
            | Expr::NewTarget { .. }
            | Expr::ImportMeta { .. }
    )
}

#[inline(always)]
fn is_leaf_stmt(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Empty | Stmt::Debugger { .. } | Stmt::Break { .. } | Stmt::Continue { .. }
    )
}

#[inline]
fn target_is_compound(target: &AssignmentTarget) -> bool {
    !matches!(target, AssignmentTarget::Identifier { .. })
}

#[inline]
fn pattern_is_compound(pattern: &BindingPattern) -> bool {
    !matches!(pattern, BindingPattern::Identifier { .. })
}

#[inline]
fn member_property_has_compound_expr(property: &MemberProperty) -> bool {
    matches!(property, MemberProperty::Computed(expr) if !is_leaf_expr(expr))
}

#[inline]
fn call_args_have_compound_expr(arguments: &[CallArgument]) -> bool {
    arguments.iter().any(|arg| match arg {
        CallArgument::Expr(expr) | CallArgument::Spread(expr) => !is_leaf_expr(expr),
    })
}

fn params_have_compound_child(params: &FunctionParams) -> bool {
    params.rest.is_some()
        || params.positional.iter().any(|element| {
            pattern_is_compound(&element.binding)
                || element
                    .default
                    .as_ref()
                    .is_some_and(|default| !is_leaf_expr(default))
        })
}

fn class_body_has_compound_child(body: &ClassBody) -> bool {
    body.heritage.as_ref().is_some_and(|h| !is_leaf_expr(h)) || !body.elements.is_empty()
}

fn var_declarators_have_compound_child(declarations: &[VarDeclarator]) -> bool {
    declarations.iter().any(|decl| {
        pattern_is_compound(&decl.binding)
            || decl.init.as_ref().is_some_and(|init| !is_leaf_expr(init))
    })
}

/// Returns `true` when `expr` contains at least one non-leaf child that could
/// extend drop recursion. Leaves and depth-1 compound nodes (e.g. `a + 1`,
/// `o.x`, `f(1, 2)`) return `false` and drop directly without heap allocation.
#[inline]
fn expr_has_compound_child(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_)
        | Expr::Identifier { .. }
        | Expr::This { .. }
        | Expr::Super { .. }
        | Expr::NewTarget { .. }
        | Expr::ImportMeta { .. } => false,
        Expr::Unary { argument, .. } | Expr::Await { argument, .. } => !is_leaf_expr(argument),
        Expr::Binary { left, right, .. } => !is_leaf_expr(left) || !is_leaf_expr(right),
        Expr::Conditional {
            test,
            consequent,
            alternate,
            ..
        } => !is_leaf_expr(test) || !is_leaf_expr(consequent) || !is_leaf_expr(alternate),
        Expr::Assignment { target, value, .. } => {
            target_is_compound(target) || !is_leaf_expr(value)
        }
        Expr::Update { target, .. } => target_is_compound(target),
        Expr::Member {
            object, property, ..
        }
        | Expr::OptionalMember {
            object, property, ..
        } => !is_leaf_expr(object) || member_property_has_compound_expr(property),
        Expr::Call {
            callee, arguments, ..
        }
        | Expr::New {
            callee, arguments, ..
        }
        | Expr::OptionalCall {
            callee, arguments, ..
        } => !is_leaf_expr(callee) || call_args_have_compound_expr(arguments),
        Expr::PrivateIn { object, .. } => !is_leaf_expr(object),
        Expr::Yield { argument, .. } => argument.as_deref().is_some_and(|arg| !is_leaf_expr(arg)),
        Expr::ImportCall {
            specifier, options, ..
        } => !is_leaf_expr(specifier) || options.as_deref().is_some_and(|opt| !is_leaf_expr(opt)),
        Expr::Array { elements, .. } => elements.iter().any(|el| match el {
            ArrayElement::Elision => false,
            ArrayElement::Expr(e) | ArrayElement::Spread(e) => !is_leaf_expr(e),
        }),
        Expr::Object { properties, .. } => properties.iter().any(|prop| {
            matches!(&prop.key, ObjectPropertyKey::Computed(key) if !is_leaf_expr(key))
                || !is_leaf_expr(&prop.value)
        }),
        Expr::Sequence { expressions, .. } | Expr::Template { expressions, .. } => {
            expressions.iter().any(|e| !is_leaf_expr(e))
        }
        Expr::TaggedTemplate {
            tag, expressions, ..
        } => !is_leaf_expr(tag) || expressions.iter().any(|e| !is_leaf_expr(e)),
        Expr::Function { params, body, .. } => {
            params_have_compound_child(params) || body.iter().any(|s| !is_leaf_stmt(s))
        }
        Expr::Class { body, .. } => class_body_has_compound_child(body),
    }
}

/// Returns `true` when `stmt` contains at least one non-leaf child that could
/// extend drop recursion. Leaves and shallow statements drop without allocating.
#[inline]
fn stmt_has_compound_child(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Empty | Stmt::Debugger { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::Expr(expr) => !is_leaf_expr(expr),
        Stmt::Return { argument, .. } | Stmt::Throw { argument, .. } => {
            argument.as_ref().is_some_and(|arg| !is_leaf_expr(arg))
        }
        Stmt::VarDecl { declarations, .. } => var_declarators_have_compound_child(declarations),
        Stmt::Block { body, .. } => body.iter().any(|s| !is_leaf_stmt(s)),
        Stmt::Labelled { body, .. } => !is_leaf_stmt(body),
        Stmt::If {
            test,
            consequent,
            alternate,
            ..
        } => {
            !is_leaf_expr(test)
                || !is_leaf_stmt(consequent)
                || alternate.as_deref().is_some_and(|alt| !is_leaf_stmt(alt))
        }
        Stmt::While { test, body, .. } | Stmt::DoWhile { body, test, .. } => {
            !is_leaf_expr(test) || !is_leaf_stmt(body)
        }
        Stmt::With { object, body, .. } => !is_leaf_expr(object) || !is_leaf_stmt(body),
        Stmt::For {
            init,
            test,
            update,
            body,
            ..
        } => {
            init.as_ref().is_some_and(|init| match init {
                ForInit::VarDecl { declarations, .. } => {
                    var_declarators_have_compound_child(declarations)
                }
                ForInit::Expr(expr) => !is_leaf_expr(expr),
            }) || test.as_ref().is_some_and(|t| !is_leaf_expr(t))
                || update.as_ref().is_some_and(|u| !is_leaf_expr(u))
                || !is_leaf_stmt(body)
        }
        Stmt::ForIn {
            left, right, body, ..
        }
        | Stmt::ForOf {
            left, right, body, ..
        } => {
            let left_compound = match left {
                ForInLeft::VarDecl { binding, init, .. } => {
                    pattern_is_compound(binding) || init.as_ref().is_some_and(|i| !is_leaf_expr(i))
                }
                ForInLeft::Target(target) => target_is_compound(target),
            };
            left_compound || !is_leaf_expr(right) || !is_leaf_stmt(body)
        }
        Stmt::Switch {
            discriminant,
            cases,
            ..
        } => {
            !is_leaf_expr(discriminant)
                || cases.iter().any(|case| {
                    case.test.as_ref().is_some_and(|t| !is_leaf_expr(t))
                        || case.consequent.iter().any(|s| !is_leaf_stmt(s))
                })
        }
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            block.iter().any(|s| !is_leaf_stmt(s))
                || handler.as_ref().is_some_and(|h| {
                    h.param.as_ref().is_some_and(pattern_is_compound)
                        || h.body.iter().any(|s| !is_leaf_stmt(s))
                })
                || finalizer
                    .as_ref()
                    .is_some_and(|fin| fin.iter().any(|s| !is_leaf_stmt(s)))
        }
        Stmt::FunctionDecl { params, body, .. } => {
            params_have_compound_child(params) || body.iter().any(|s| !is_leaf_stmt(s))
        }
        Stmt::ClassDecl { body, .. } => class_body_has_compound_child(body),
        Stmt::ModuleDecl(decl) => match decl {
            ModuleDecl::Export(ExportDecl::Default { declaration, .. }) => match declaration {
                DefaultExport::Declaration(stmt) => !is_leaf_stmt(stmt),
                DefaultExport::Expression(expr) => !is_leaf_expr(expr),
            },
            ModuleDecl::Export(ExportDecl::Declaration { declaration, .. }) => {
                !is_leaf_stmt(declaration)
            }
            ModuleDecl::Import(_)
            | ModuleDecl::Export(ExportDecl::Named { .. } | ExportDecl::All { .. }) => false,
        },
    }
}

#[inline]
fn push_expr(work: &mut Vec<Work>, expr: &mut Expr) {
    if expr_has_compound_child(expr) {
        work.push(Work::Expr(std::mem::replace(expr, empty_expr())));
    }
}

#[inline]
fn push_stmt(work: &mut Vec<Work>, stmt: &mut Stmt) {
    if stmt_has_compound_child(stmt) {
        work.push(Work::Stmt(Box::new(std::mem::replace(stmt, Stmt::Empty))));
    }
}

fn push_member_property(work: &mut Vec<Work>, property: &mut MemberProperty) {
    if let MemberProperty::Computed(expr) = property {
        push_expr(work, expr);
    }
}

fn push_call_arguments(work: &mut Vec<Work>, arguments: &mut Vec<CallArgument>) {
    for mut arg in std::mem::take(arguments) {
        match &mut arg {
            CallArgument::Expr(expr) | CallArgument::Spread(expr) => push_expr(work, expr),
        }
    }
}

fn push_params(work: &mut Vec<Work>, params: &mut FunctionParams) {
    for mut element in std::mem::take(&mut params.positional) {
        work.push(Work::Pattern(element.binding));
        if let Some(default) = &mut element.default {
            push_expr(work, default);
        }
    }
    if let Some(rest) = params.rest.take() {
        work.push(Work::Pattern(*rest));
    }
}

fn push_class_key(work: &mut Vec<Work>, key: &mut ClassMemberKey) {
    if let ClassMemberKey::Computed(expr) = key {
        push_expr(work, expr);
    }
}

fn push_class_body(work: &mut Vec<Work>, body: &mut ClassBody) {
    if let Some(mut heritage) = body.heritage.take() {
        push_expr(work, &mut heritage);
    }
    for mut element in std::mem::take(&mut body.elements) {
        match &mut element {
            ClassElement::Method(member) => {
                push_class_key(work, &mut member.key);
                push_expr(work, &mut member.value);
            }
            ClassElement::Field(field) => {
                push_class_key(work, &mut field.key);
                if let Some(init) = &mut field.initializer {
                    push_expr(work, init);
                }
            }
            ClassElement::StaticBlock(block) => {
                for mut stmt in std::mem::take(&mut block.body) {
                    push_stmt(work, &mut stmt);
                }
            }
        }
    }
}

fn push_var_declarators(work: &mut Vec<Work>, declarations: &mut Vec<VarDeclarator>) {
    for mut decl in std::mem::take(declarations) {
        work.push(Work::Pattern(decl.binding));
        if let Some(init) = &mut decl.init {
            push_expr(work, init);
        }
    }
}

fn push_target(work: &mut Vec<Work>, target: &mut AssignmentTarget) {
    let dummy = AssignmentTarget::Identifier {
        name: String::new(),
        span: Span::new(0, 0),
        parenthesized: false,
    };
    if !matches!(target, AssignmentTarget::Identifier { .. }) {
        work.push(Work::Target(std::mem::replace(target, dummy)));
    }
}

fn drain_expr(expr: &mut Expr, work: &mut Vec<Work>) {
    match expr {
        Expr::Literal(_)
        | Expr::Identifier { .. }
        | Expr::This { .. }
        | Expr::Super { .. }
        | Expr::NewTarget { .. }
        | Expr::ImportMeta { .. } => {}
        Expr::Array { elements, .. } => {
            for mut element in std::mem::take(elements) {
                match &mut element {
                    ArrayElement::Elision => {}
                    ArrayElement::Expr(e) | ArrayElement::Spread(e) => push_expr(work, e),
                }
            }
        }
        Expr::Object { properties, .. } => {
            for mut prop in std::mem::take(properties) {
                if let ObjectPropertyKey::Computed(key) = &mut prop.key {
                    push_expr(work, key);
                }
                push_expr(work, &mut prop.value);
            }
        }
        Expr::Sequence { expressions, .. } | Expr::Template { expressions, .. } => {
            for mut e in std::mem::take(expressions) {
                push_expr(work, &mut e);
            }
        }
        Expr::TaggedTemplate {
            tag, expressions, ..
        } => {
            push_expr(work, tag);
            for mut e in std::mem::take(expressions) {
                push_expr(work, &mut e);
            }
        }
        Expr::Unary { argument, .. } | Expr::Await { argument, .. } => {
            push_expr(work, argument);
        }
        Expr::Binary { left, right, .. } => {
            push_expr(work, left);
            push_expr(work, right);
        }
        Expr::Conditional {
            test,
            consequent,
            alternate,
            ..
        } => {
            push_expr(work, test);
            push_expr(work, consequent);
            push_expr(work, alternate);
        }
        Expr::Assignment { target, value, .. } => {
            push_target(work, target);
            push_expr(work, value);
        }
        Expr::Update { target, .. } => {
            push_target(work, target);
        }
        Expr::Call {
            callee, arguments, ..
        }
        | Expr::New {
            callee, arguments, ..
        }
        | Expr::OptionalCall {
            callee, arguments, ..
        } => {
            push_expr(work, callee);
            push_call_arguments(work, arguments);
        }
        Expr::Function { params, body, .. } => {
            push_params(work, params);
            for mut stmt in std::mem::take(body) {
                push_stmt(work, &mut stmt);
            }
        }
        Expr::Yield { argument, .. } => {
            if let Some(argument) = argument {
                push_expr(work, argument);
            }
        }
        Expr::Class { body, .. } => {
            push_class_body(work, body);
        }
        Expr::Member {
            object, property, ..
        }
        | Expr::OptionalMember {
            object, property, ..
        } => {
            push_expr(work, object);
            push_member_property(work, property);
        }
        Expr::PrivateIn { object, .. } => {
            push_expr(work, object);
        }
        Expr::ImportCall {
            specifier, options, ..
        } => {
            push_expr(work, specifier);
            if let Some(options) = options {
                push_expr(work, options);
            }
        }
    }
}

fn drain_stmt(stmt: &mut Stmt, work: &mut Vec<Work>) {
    match stmt {
        Stmt::Empty | Stmt::Debugger { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::Expr(expr) => push_expr(work, expr),
        Stmt::Block { body, .. } => {
            for mut s in std::mem::take(body) {
                push_stmt(work, &mut s);
            }
        }
        Stmt::If {
            test,
            consequent,
            alternate,
            ..
        } => {
            push_expr(work, test);
            push_stmt(work, consequent);
            if let Some(alternate) = alternate {
                push_stmt(work, alternate);
            }
        }
        Stmt::While { test, body, .. } | Stmt::DoWhile { body, test, .. } => {
            push_expr(work, test);
            push_stmt(work, body);
        }
        Stmt::For {
            init,
            test,
            update,
            body,
            ..
        } => {
            if let Some(mut init) = init.take() {
                match &mut init {
                    ForInit::VarDecl { declarations, .. } => {
                        push_var_declarators(work, declarations);
                    }
                    ForInit::Expr(expr) => push_expr(work, expr),
                }
            }
            if let Some(test) = test {
                push_expr(work, test);
            }
            if let Some(update) = update {
                push_expr(work, update);
            }
            push_stmt(work, body);
        }
        Stmt::ForIn {
            left, right, body, ..
        }
        | Stmt::ForOf {
            left, right, body, ..
        } => {
            match left {
                ForInLeft::VarDecl { binding, init, .. } => {
                    let dummy = BindingPattern::Identifier {
                        name: String::new(),
                        span: Span::new(0, 0),
                    };
                    work.push(Work::Pattern(std::mem::replace(binding, dummy)));
                    if let Some(init) = init {
                        push_expr(work, init);
                    }
                }
                ForInLeft::Target(target) => push_target(work, target),
            }
            push_expr(work, right);
            push_stmt(work, body);
        }
        Stmt::Switch {
            discriminant,
            cases,
            ..
        } => {
            push_expr(work, discriminant);
            for mut case in std::mem::take(cases) {
                if let Some(test) = &mut case.test {
                    push_expr(work, test);
                }
                for mut s in case.consequent {
                    push_stmt(work, &mut s);
                }
            }
        }
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            for mut s in std::mem::take(block) {
                push_stmt(work, &mut s);
            }
            if let Some(handler) = handler.take() {
                if let Some(param) = handler.param {
                    work.push(Work::Pattern(param));
                }
                for mut s in handler.body {
                    push_stmt(work, &mut s);
                }
            }
            if let Some(finalizer) = finalizer.take() {
                for mut s in finalizer {
                    push_stmt(work, &mut s);
                }
            }
        }
        Stmt::FunctionDecl { params, body, .. } => {
            push_params(work, params);
            for mut s in std::mem::take(body) {
                push_stmt(work, &mut s);
            }
        }
        Stmt::ClassDecl { body, .. } => {
            push_class_body(work, body);
        }
        Stmt::Labelled { body, .. } => {
            push_stmt(work, body);
        }
        Stmt::Return { argument, .. } | Stmt::Throw { argument, .. } => {
            if let Some(argument) = argument {
                push_expr(work, argument);
            }
        }
        Stmt::VarDecl { declarations, .. } => {
            push_var_declarators(work, declarations);
        }
        Stmt::With { object, body, .. } => {
            push_expr(work, object);
            push_stmt(work, body);
        }
        Stmt::ModuleDecl(decl) => {
            if let ModuleDecl::Export(export) = decl {
                match export {
                    ExportDecl::Named { .. } | ExportDecl::All { .. } => {}
                    ExportDecl::Default { declaration, .. } => match declaration {
                        DefaultExport::Declaration(stmt) => push_stmt(work, stmt),
                        DefaultExport::Expression(expr) => push_expr(work, expr),
                    },
                    ExportDecl::Declaration { declaration, .. } => push_stmt(work, declaration),
                }
            }
        }
    }
}

fn drain_target(target: AssignmentTarget, work: &mut Vec<Work>) {
    match target {
        AssignmentTarget::Identifier { .. } => {}
        AssignmentTarget::Member {
            mut object,
            mut property,
            ..
        } => {
            push_expr(work, &mut object);
            push_member_property(work, &mut property);
        }
        AssignmentTarget::CallExpression { mut call, .. } => {
            push_expr(work, &mut call);
        }
        AssignmentTarget::ArrayPattern { elements, rest, .. } => {
            for mut element in elements.into_iter().flatten() {
                work.push(Work::Target(element.target));
                if let Some(default) = &mut element.default {
                    push_expr(work, default);
                }
            }
            if let Some(rest) = rest {
                work.push(Work::Target(*rest));
            }
        }
        AssignmentTarget::ObjectPattern {
            properties, rest, ..
        } => {
            for mut prop in properties {
                if let AssignmentTargetPropertyKey::Computed(key) = &mut prop.key {
                    push_expr(work, key);
                }
                work.push(Work::Target(prop.target));
                if let Some(default) = &mut prop.default {
                    push_expr(work, default);
                }
            }
            if let Some(rest) = rest {
                work.push(Work::Target(*rest));
            }
        }
    }
}

fn drain_pattern(pattern: BindingPattern, work: &mut Vec<Work>) {
    match pattern {
        BindingPattern::Identifier { .. } => {}
        BindingPattern::Array { elements, rest, .. } => {
            for mut element in elements.into_iter().flatten() {
                work.push(Work::Pattern(element.binding));
                if let Some(default) = &mut element.default {
                    push_expr(work, default);
                }
            }
            if let Some(rest) = rest {
                work.push(Work::Pattern(*rest));
            }
        }
        BindingPattern::Object {
            properties, rest, ..
        } => {
            for mut prop in properties {
                if let ObjectBindingPropertyKey::Computed(key) = &mut prop.key {
                    push_expr(work, key);
                }
                work.push(Work::Pattern(prop.binding));
                if let Some(default) = &mut prop.default {
                    push_expr(work, default);
                }
            }
            if let Some(rest) = rest {
                work.push(Work::Pattern(*rest));
            }
        }
    }
}

#[cold]
#[inline(never)]
fn drain_worklist(mut work: Vec<Work>) {
    while let Some(item) = work.pop() {
        match item {
            Work::Expr(mut expr) => drain_expr(&mut expr, &mut work),
            Work::Stmt(mut stmt) => drain_stmt(&mut stmt, &mut work),
            Work::Target(target) => drain_target(target, &mut work),
            Work::Pattern(pattern) => drain_pattern(pattern, &mut work),
        }
    }
}

impl Drop for Expr {
    fn drop(&mut self) {
        if !expr_has_compound_child(self) {
            return;
        }
        let mut work = Vec::new();
        drain_expr(self, &mut work);
        if !work.is_empty() {
            drain_worklist(work);
        }
    }
}

impl Drop for Stmt {
    fn drop(&mut self) {
        if !stmt_has_compound_child(self) {
            return;
        }
        let mut work = Vec::new();
        drain_stmt(self, &mut work);
        if !work.is_empty() {
            drain_worklist(work);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression::{BinaryOp, Literal};

    #[test]
    fn shallow_expr_and_stmt_skip_worklist_drop() {
        let span = Span::new(0, 1);
        let shallow_bin = Expr::Binary {
            left: Box::new(Expr::Literal(Literal::Number {
                raw: "1".to_owned(),
                span,
            })),
            op: BinaryOp::Add,
            right: Box::new(Expr::Identifier {
                name: "x".to_owned(),
                span,
            }),
            span,
        };
        assert!(!expr_has_compound_child(&shallow_bin));

        let nested_bin = Expr::Binary {
            left: Box::new(shallow_bin),
            op: BinaryOp::Add,
            right: Box::new(Expr::Literal(Literal::Number {
                raw: "2".to_owned(),
                span,
            })),
            span,
        };
        assert!(expr_has_compound_child(&nested_bin));

        let shallow_stmt = Stmt::Return {
            argument: Some(Expr::Identifier {
                name: "x".to_owned(),
                span,
            }),
            span,
        };
        assert!(!stmt_has_compound_child(&shallow_stmt));
    }

    #[test]
    fn deep_expr_and_stmt_chains_drop_safely_on_small_stack() {
        let handle = std::thread::Builder::new()
            .name("qjs-ast-drop-2m".to_owned())
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let span = Span::new(0, 1);
                let mut expr = Expr::Literal(Literal::Number {
                    raw: "0".to_owned(),
                    span,
                });
                for _ in 0..50_000 {
                    expr = Expr::Binary {
                        left: Box::new(expr),
                        op: BinaryOp::Add,
                        right: Box::new(Expr::Literal(Literal::Number {
                            raw: "1".to_owned(),
                            span,
                        })),
                        span,
                    };
                }
                drop(expr);

                let mut stmt = Stmt::Empty;
                for _ in 0..50_000 {
                    stmt = Stmt::Block {
                        body: vec![stmt],
                        span,
                    };
                }
                drop(stmt);
            })
            .expect("spawn 2 MiB thread");
        handle
            .join()
            .expect("deep AST drop must not overflow stack");
    }
}
