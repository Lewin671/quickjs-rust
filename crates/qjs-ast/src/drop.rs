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
fn push_expr(work: &mut Vec<Work>, expr: &mut Expr) {
    if !is_leaf_expr(expr) {
        work.push(Work::Expr(std::mem::replace(expr, empty_expr())));
    }
}

#[inline]
fn push_stmt(work: &mut Vec<Work>, stmt: &mut Stmt) {
    if !is_leaf_stmt(stmt) {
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
        if is_leaf_expr(self) {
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
        if is_leaf_stmt(self) {
            return;
        }
        let mut work = Vec::new();
        drain_stmt(self, &mut work);
        if !work.is_empty() {
            drain_worklist(work);
        }
    }
}
