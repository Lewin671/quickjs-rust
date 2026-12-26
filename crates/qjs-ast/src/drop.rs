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

#[inline(always)]
fn c_expr(expr: &Expr) -> bool {
    !is_leaf_expr(expr)
}

#[inline(always)]
fn c_opt_expr(expr: Option<&Expr>) -> bool {
    expr.is_some_and(c_expr)
}

#[inline(always)]
fn c_exprs(exprs: &[Expr]) -> bool {
    exprs.iter().any(c_expr)
}

#[inline(always)]
fn c_stmt(stmt: &Stmt) -> bool {
    !is_leaf_stmt(stmt)
}

#[inline(always)]
fn c_opt_stmt(stmt: Option<&Stmt>) -> bool {
    stmt.is_some_and(c_stmt)
}

#[inline(always)]
fn c_stmts(stmts: &[Stmt]) -> bool {
    stmts.iter().any(c_stmt)
}

#[inline(always)]
fn c_target(target: &AssignmentTarget) -> bool {
    !matches!(target, AssignmentTarget::Identifier { .. })
}

#[inline(always)]
fn c_pattern(pattern: &BindingPattern) -> bool {
    !matches!(pattern, BindingPattern::Identifier { .. })
}

fn c_params(params: &FunctionParams) -> bool {
    params.rest.is_some()
        || params
            .positional
            .iter()
            .any(|el| c_pattern(&el.binding) || c_opt_expr(el.default.as_ref()))
}

fn c_class_body(body: &ClassBody) -> bool {
    c_opt_expr(body.heritage.as_deref()) || !body.elements.is_empty()
}

fn c_var_decls(decls: &[VarDeclarator]) -> bool {
    decls
        .iter()
        .any(|d| c_pattern(&d.binding) || c_opt_expr(d.init.as_ref()))
}

/// Returns `true` when `expr` contains at least one non-leaf child that could
/// extend drop recursion. Leaves and depth-1 compound nodes (e.g. `a + 1`,
/// `o.x`, `f(1, 2)`) return `false` and drop directly without heap allocation.
fn expr_has_compound_child(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_)
        | Expr::Identifier { .. }
        | Expr::This { .. }
        | Expr::Super { .. }
        | Expr::NewTarget { .. }
        | Expr::ImportMeta { .. } => false,
        Expr::Unary { argument, .. } | Expr::Await { argument, .. } => c_expr(argument),
        Expr::Binary { left, right, .. } => c_expr(left) || c_expr(right),
        Expr::Conditional {
            test,
            consequent,
            alternate,
            ..
        } => c_expr(test) || c_expr(consequent) || c_expr(alternate),
        Expr::Assignment { target, value, .. } => c_target(target) || c_expr(value),
        Expr::Update { target, .. } => c_target(target),
        Expr::Member {
            object, property, ..
        }
        | Expr::OptionalMember {
            object, property, ..
        } => c_expr(object) || matches!(property, MemberProperty::Computed(expr) if c_expr(expr)),
        Expr::Call {
            callee, arguments, ..
        }
        | Expr::New {
            callee, arguments, ..
        }
        | Expr::OptionalCall {
            callee, arguments, ..
        } => {
            c_expr(callee)
                || arguments.iter().any(|arg| match arg {
                    CallArgument::Expr(e) | CallArgument::Spread(e) => c_expr(e),
                })
        }
        Expr::PrivateIn { object, .. } => c_expr(object),
        Expr::Yield { argument, .. } => c_opt_expr(argument.as_deref()),
        Expr::ImportCall {
            specifier, options, ..
        } => c_expr(specifier) || c_opt_expr(options.as_deref()),
        Expr::Array { elements, .. } => elements.iter().any(|el| match el {
            ArrayElement::Elision => false,
            ArrayElement::Expr(e) | ArrayElement::Spread(e) => c_expr(e),
        }),
        Expr::Object { properties, .. } => properties.iter().any(|prop| {
            matches!(&prop.key, ObjectPropertyKey::Computed(k) if c_expr(k)) || c_expr(&prop.value)
        }),
        Expr::Sequence { expressions, .. } | Expr::Template { expressions, .. } => {
            c_exprs(expressions)
        }
        Expr::TaggedTemplate {
            tag, expressions, ..
        } => c_expr(tag) || c_exprs(expressions),
        Expr::Function { params, body, .. } => c_params(params) || c_stmts(body),
        Expr::Class { body, .. } => c_class_body(body),
    }
}

/// Returns `true` when `stmt` contains at least one non-leaf child that could
/// extend drop recursion. Leaves and shallow statements drop without allocating.
fn stmt_has_compound_child(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Empty | Stmt::Debugger { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::Expr(expr) => c_expr(expr),
        Stmt::Return { argument, .. } | Stmt::Throw { argument, .. } => {
            c_opt_expr(argument.as_ref())
        }
        Stmt::VarDecl { declarations, .. } => c_var_decls(declarations),
        Stmt::Block { body, .. } => c_stmts(body),
        Stmt::Labelled { body, .. } => c_stmt(body),
        Stmt::If {
            test,
            consequent,
            alternate,
            ..
        } => c_expr(test) || c_stmt(consequent) || c_opt_stmt(alternate.as_deref()),
        Stmt::While { test, body, .. } | Stmt::DoWhile { body, test, .. } => {
            c_expr(test) || c_stmt(body)
        }
        Stmt::With { object, body, .. } => c_expr(object) || c_stmt(body),
        Stmt::For {
            init,
            test,
            update,
            body,
            ..
        } => {
            init.as_ref().is_some_and(|init| match init {
                ForInit::VarDecl { declarations, .. } => c_var_decls(declarations),
                ForInit::Expr(expr) => c_expr(expr),
            }) || c_opt_expr(test.as_ref())
                || c_opt_expr(update.as_ref())
                || c_stmt(body)
        }
        Stmt::ForIn {
            left, right, body, ..
        }
        | Stmt::ForOf {
            left, right, body, ..
        } => {
            let left_compound = match left {
                ForInLeft::VarDecl { binding, init, .. } => {
                    c_pattern(binding) || c_opt_expr(init.as_ref())
                }
                ForInLeft::Target(target) => c_target(target),
            };
            left_compound || c_expr(right) || c_stmt(body)
        }
        Stmt::Switch {
            discriminant,
            cases,
            ..
        } => {
            c_expr(discriminant)
                || cases
                    .iter()
                    .any(|case| c_opt_expr(case.test.as_ref()) || c_stmts(&case.consequent))
        }
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            c_stmts(block)
                || handler
                    .as_ref()
                    .is_some_and(|h| h.param.as_ref().is_some_and(c_pattern) || c_stmts(&h.body))
                || finalizer.as_deref().is_some_and(c_stmts)
        }
        Stmt::FunctionDecl { params, body, .. } => c_params(params) || c_stmts(body),
        Stmt::ClassDecl { body, .. } => c_class_body(body),
        Stmt::ModuleDecl(decl) => match decl {
            ModuleDecl::Export(ExportDecl::Default { declaration, .. }) => match declaration {
                DefaultExport::Declaration(stmt) => c_stmt(stmt),
                DefaultExport::Expression(expr) => c_expr(expr),
            },
            ModuleDecl::Export(ExportDecl::Declaration { declaration, .. }) => c_stmt(declaration),
            ModuleDecl::Import(_)
            | ModuleDecl::Export(ExportDecl::Named { .. } | ExportDecl::All { .. }) => false,
        },
    }
}

#[inline(never)]
fn push_expr(work: &mut Vec<Work>, expr: &mut Expr) {
    if expr_has_compound_child(expr) {
        work.push(Work::Expr(std::mem::replace(expr, empty_expr())));
    }
}

#[inline(never)]
fn push_opt_expr(work: &mut Vec<Work>, expr: Option<&mut Expr>) {
    if let Some(expr) = expr {
        push_expr(work, expr);
    }
}

#[inline(never)]
fn push_exprs(work: &mut Vec<Work>, exprs: &mut Vec<Expr>) {
    for mut expr in std::mem::take(exprs) {
        push_expr(work, &mut expr);
    }
}

#[inline(never)]
fn push_stmt(work: &mut Vec<Work>, stmt: &mut Stmt) {
    if stmt_has_compound_child(stmt) {
        work.push(Work::Stmt(Box::new(std::mem::replace(stmt, Stmt::Empty))));
    }
}

#[inline(never)]
fn push_opt_stmt(work: &mut Vec<Work>, stmt: Option<&mut Stmt>) {
    if let Some(stmt) = stmt {
        push_stmt(work, stmt);
    }
}

#[inline(never)]
fn push_stmts(work: &mut Vec<Work>, stmts: &mut Vec<Stmt>) {
    for mut stmt in std::mem::take(stmts) {
        push_stmt(work, &mut stmt);
    }
}

#[inline(never)]
fn push_target(work: &mut Vec<Work>, target: &mut AssignmentTarget) {
    if c_target(target) {
        let dummy = AssignmentTarget::Identifier {
            name: String::new(),
            span: Span::new(0, 0),
            parenthesized: false,
        };
        work.push(Work::Target(std::mem::replace(target, dummy)));
    }
}

#[inline(never)]
fn push_target_owned(work: &mut Vec<Work>, target: AssignmentTarget) {
    if c_target(&target) {
        work.push(Work::Target(target));
    }
}

#[inline(never)]
fn push_pattern(work: &mut Vec<Work>, pattern: &mut BindingPattern) {
    if c_pattern(pattern) {
        let dummy = BindingPattern::Identifier {
            name: String::new(),
            span: Span::new(0, 0),
        };
        work.push(Work::Pattern(std::mem::replace(pattern, dummy)));
    }
}

#[inline(never)]
fn push_pattern_owned(work: &mut Vec<Work>, pattern: BindingPattern) {
    if c_pattern(&pattern) {
        work.push(Work::Pattern(pattern));
    }
}

#[inline(never)]
fn push_params(work: &mut Vec<Work>, params: &mut FunctionParams) {
    for mut element in std::mem::take(&mut params.positional) {
        push_pattern_owned(work, element.binding);
        push_opt_expr(work, element.default.as_mut());
    }
    if let Some(rest) = params.rest.take() {
        push_pattern_owned(work, *rest);
    }
}

#[inline(never)]
fn push_class_body(work: &mut Vec<Work>, body: &mut ClassBody) {
    push_opt_expr(work, body.heritage.as_deref_mut());
    for mut element in std::mem::take(&mut body.elements) {
        match &mut element {
            ClassElement::Method(member) => {
                if let ClassMemberKey::Computed(key) = &mut member.key {
                    push_expr(work, key);
                }
                push_expr(work, &mut member.value);
            }
            ClassElement::Field(field) => {
                if let ClassMemberKey::Computed(key) = &mut field.key {
                    push_expr(work, key);
                }
                push_opt_expr(work, field.initializer.as_mut());
            }
            ClassElement::StaticBlock(block) => push_stmts(work, &mut block.body),
        }
    }
}

#[inline(never)]
fn push_var_decls(work: &mut Vec<Work>, declarations: &mut Vec<VarDeclarator>) {
    for mut decl in std::mem::take(declarations) {
        push_pattern_owned(work, decl.binding);
        push_opt_expr(work, decl.init.as_mut());
    }
}

macro_rules! push_all {
    ($work:expr; $(expr($e:expr)),* $(,)?) => {{
        $(push_expr($work, $e);)*
    }};
}

macro_rules! drain_destructuring {
    (
        $work:expr, $push_owned:ident, $key_computed:path,
        array($elements:expr, $rest:expr, $field:ident)
    ) => {{
        for mut element in $elements.into_iter().flatten() {
            $push_owned($work, element.$field);
            push_opt_expr($work, element.default.as_mut());
        }
        if let Some(rest) = $rest {
            $push_owned($work, *rest);
        }
    }};
    (
        $work:expr, $push_owned:ident, $key_computed:path,
        object($properties:expr, $rest:expr, $field:ident)
    ) => {{
        for mut prop in $properties {
            if let $key_computed(key) = &mut prop.key {
                push_expr($work, key);
            }
            $push_owned($work, prop.$field);
            push_opt_expr($work, prop.default.as_mut());
        }
        if let Some(rest) = $rest {
            $push_owned($work, *rest);
        }
    }};
}

#[inline(never)]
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
            push_exprs(work, expressions);
        }
        Expr::TaggedTemplate {
            tag, expressions, ..
        } => {
            push_expr(work, tag);
            push_exprs(work, expressions);
        }
        Expr::Unary { argument, .. } | Expr::Await { argument, .. } => push_expr(work, argument),
        Expr::Binary { left, right, .. } => push_all!(work; expr(left), expr(right)),
        Expr::Conditional {
            test,
            consequent,
            alternate,
            ..
        } => push_all!(work; expr(test), expr(consequent), expr(alternate)),
        Expr::Assignment { target, value, .. } => {
            push_target(work, target);
            push_expr(work, value);
        }
        Expr::Update { target, .. } => push_target(work, target),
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
            for mut arg in std::mem::take(arguments) {
                match &mut arg {
                    CallArgument::Expr(e) | CallArgument::Spread(e) => push_expr(work, e),
                }
            }
        }
        Expr::Function { params, body, .. } => {
            push_params(work, params);
            push_stmts(work, body);
        }
        Expr::Yield { argument, .. } => push_opt_expr(work, argument.as_deref_mut()),
        Expr::Class { body, .. } => push_class_body(work, body),
        Expr::Member {
            object, property, ..
        }
        | Expr::OptionalMember {
            object, property, ..
        } => {
            push_expr(work, object);
            if let MemberProperty::Computed(expr) = property {
                push_expr(work, expr);
            }
        }
        Expr::PrivateIn { object, .. } => push_expr(work, object),
        Expr::ImportCall {
            specifier, options, ..
        } => {
            push_expr(work, specifier);
            push_opt_expr(work, options.as_deref_mut());
        }
    }
}

#[inline(never)]
fn drain_stmt(stmt: &mut Stmt, work: &mut Vec<Work>) {
    match stmt {
        Stmt::Empty | Stmt::Debugger { .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::Expr(expr) => push_expr(work, expr),
        Stmt::Block { body, .. } => push_stmts(work, body),
        Stmt::If {
            test,
            consequent,
            alternate,
            ..
        } => {
            push_expr(work, test);
            push_stmt(work, consequent);
            push_opt_stmt(work, alternate.as_deref_mut());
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
                    ForInit::VarDecl { declarations, .. } => push_var_decls(work, declarations),
                    ForInit::Expr(expr) => push_expr(work, expr),
                }
            }
            push_opt_expr(work, test.as_mut());
            push_opt_expr(work, update.as_mut());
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
                    push_pattern(work, binding);
                    push_opt_expr(work, init.as_mut());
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
                push_opt_expr(work, case.test.as_mut());
                push_stmts(work, &mut case.consequent);
            }
        }
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            push_stmts(work, block);
            if let Some(mut handler) = handler.take() {
                if let Some(param) = handler.param {
                    push_pattern_owned(work, param);
                }
                push_stmts(work, &mut handler.body);
            }
            if let Some(mut finalizer) = finalizer.take() {
                push_stmts(work, &mut finalizer);
            }
        }
        Stmt::FunctionDecl { params, body, .. } => {
            push_params(work, params);
            push_stmts(work, body);
        }
        Stmt::ClassDecl { body, .. } => push_class_body(work, body),
        Stmt::Labelled { body, .. } => push_stmt(work, body),
        Stmt::Return { argument, .. } | Stmt::Throw { argument, .. } => {
            push_opt_expr(work, argument.as_mut());
        }
        Stmt::VarDecl { declarations, .. } => push_var_decls(work, declarations),
        Stmt::With { object, body, .. } => {
            push_expr(work, object);
            push_stmt(work, body);
        }
        Stmt::ModuleDecl(ModuleDecl::Export(export)) => match export {
            ExportDecl::Named { .. } | ExportDecl::All { .. } => {}
            ExportDecl::Default { declaration, .. } => match declaration {
                DefaultExport::Declaration(stmt) => push_stmt(work, stmt),
                DefaultExport::Expression(expr) => push_expr(work, expr),
            },
            ExportDecl::Declaration { declaration, .. } => push_stmt(work, declaration),
        },
        Stmt::ModuleDecl(ModuleDecl::Import(_)) => {}
    }
}

#[inline(never)]
fn drain_target(target: AssignmentTarget, work: &mut Vec<Work>) {
    match target {
        AssignmentTarget::Identifier { .. } => {}
        AssignmentTarget::Member {
            mut object,
            mut property,
            ..
        } => {
            push_expr(work, &mut object);
            if let MemberProperty::Computed(expr) = &mut property {
                push_expr(work, expr);
            }
        }
        AssignmentTarget::CallExpression { mut call, .. } => push_expr(work, &mut call),
        AssignmentTarget::ArrayPattern { elements, rest, .. } => {
            drain_destructuring!(
                work,
                push_target_owned,
                AssignmentTargetPropertyKey::Computed,
                array(elements, rest, target)
            );
        }
        AssignmentTarget::ObjectPattern {
            properties, rest, ..
        } => {
            drain_destructuring!(
                work,
                push_target_owned,
                AssignmentTargetPropertyKey::Computed,
                object(properties, rest, target)
            );
        }
    }
}

#[inline(never)]
fn drain_pattern(pattern: BindingPattern, work: &mut Vec<Work>) {
    match pattern {
        BindingPattern::Identifier { .. } => {}
        BindingPattern::Array { elements, rest, .. } => {
            drain_destructuring!(
                work,
                push_pattern_owned,
                ObjectBindingPropertyKey::Computed,
                array(elements, rest, binding)
            );
        }
        BindingPattern::Object {
            properties, rest, ..
        } => {
            drain_destructuring!(
                work,
                push_pattern_owned,
                ObjectBindingPropertyKey::Computed,
                object(properties, rest, binding)
            );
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

macro_rules! impl_iterative_drop {
    ($ty:ty, $is_leaf:ident, $has_compound:ident, $drain:ident, $drop_slow:ident) => {
        #[cold]
        #[inline(never)]
        fn $drop_slow(node: &mut $ty) {
            if !$has_compound(node) {
                return;
            }
            let mut work = Vec::new();
            $drain(node, &mut work);
            if !work.is_empty() {
                drain_worklist(work);
            }
        }

        impl Drop for $ty {
            #[inline]
            fn drop(&mut self) {
                if !$is_leaf(self) {
                    $drop_slow(self);
                }
            }
        }
    };
}

impl_iterative_drop!(
    Expr,
    is_leaf_expr,
    expr_has_compound_child,
    drain_expr,
    drop_expr_compound
);
impl_iterative_drop!(
    Stmt,
    is_leaf_stmt,
    stmt_has_compound_child,
    drain_stmt,
    drop_stmt_compound
);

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
