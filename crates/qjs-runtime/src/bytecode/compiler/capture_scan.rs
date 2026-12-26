//! Lightweight read-only AST pre-scanner for nested function/class captures.
//!
//! Predicting the enclosing bindings a nested function or class body will
//! capture before compiling it lets `compile_nested_function_body` and
//! `compile_with_class_captures` pre-declare those `from_env` slots up front
//! and compile in a single pass instead of compiling, lowering, and verifying
//! every capturing function twice (or $2^d$ times for $d$-deep closures).
//!
//! Callers still validate the compiled `Bytecode` against
//! `Compiler::active_lexical_captures` and verify every pre-declared slot was
//! used or forwarded, falling back to the classic two-pass path on any rare
//! mismatch (`eval`, parameter-default shadowing, `delete ident`, or extreme
//! AST nesting depth). That guarantees bit-identical emitted bytecode.

use qjs_ast::{
    ArrayElement, AssignmentTarget, BindingPattern, CallArgument, ClassBody, ClassElement,
    ClassMemberKey, Expr, ForInLeft, ForInit, FunctionParams, MemberProperty,
    ObjectBindingPropertyKey, ObjectPropertyKey, Stmt, UnaryOp, VarKind,
};

use crate::bytecode::compiler::Compiler;
use crate::bytecode::compiler_lexical::LexicalCapture;

const MAX_SCAN_DEPTH: u32 = 128;

impl Compiler {
    /// Predicts the parent bindings that a nested function with `(params, body)`
    /// will capture so it can compile in a single pass.
    #[inline(never)]
    pub(in crate::bytecode) fn pre_scan_function_captures(
        &self,
        params: &FunctionParams,
        body: &[Stmt],
        local_names: &[String],
        self_name: Option<&str>,
        exclude_name: Option<&str>,
        arguments_owner: bool,
    ) -> Vec<LexicalCapture> {
        let mut scanner = CaptureScanner::new(
            self,
            local_names,
            self_name,
            exclude_name,
            !arguments_owner
                && self.arguments_owner
                && !self.global_scope
                && self.resolve_local_slot("arguments").is_none(),
        );
        scanner.scan_params_exprs(params);
        let mark = scanner.shadow_stack.len();
        scanner.push_block_lexical_shadows(body);
        scanner.scan_stmts(body);
        scanner.shadow_stack.truncate(mark);
        scanner.finish()
    }

    /// Predicts the parent bindings that a class field initializer expression
    /// will capture so it can compile in a single pass.
    #[inline(never)]
    pub(in crate::bytecode) fn pre_scan_expr_captures(
        &self,
        expr: &Expr,
        local_names: &[String],
        exclude_name: Option<&str>,
    ) -> Vec<LexicalCapture> {
        let mut scanner = CaptureScanner::new(self, local_names, None, exclude_name, false);
        scanner.scan_expr(expr);
        scanner.finish()
    }

    pub(in crate::bytecode) fn captured_lexical_specs<'a>(
        &self,
        captures: &'a [LexicalCapture],
    ) -> Vec<(&'a str, &'a str, bool)> {
        captures
            .iter()
            .map(|capture| {
                (
                    capture.name.as_str(),
                    capture.storage_name.as_str(),
                    self.locals[capture.slot].mutable,
                )
            })
            .collect()
    }
}

pub(in crate::bytecode) fn captures_match_slots(
    predicted: &[LexicalCapture],
    actual: &[LexicalCapture],
) -> bool {
    predicted.len() == actual.len()
        && predicted
            .iter()
            .all(|pred| actual.iter().any(|act| act.slot == pred.slot))
}

struct CaptureScanner<'a> {
    parent: &'a Compiler,
    has_lexical_scopes: bool,
    root_local_names: &'a [String],
    self_name: Option<&'a str>,
    exclude_name: Option<&'a str>,
    skip_arguments: bool,
    shadow_stack: Vec<&'a str>,
    nested_fn_depth: u32,
    ast_depth: u32,
    aborted: bool,
    has_direct_eval: bool,
    refs: Vec<(&'a str, bool)>,
}

fn sort_refs(slice: &mut [(&str, bool)]) {
    fn sift_down(slice: &mut [(&str, bool)], mut root: usize, end: usize) {
        loop {
            let mut child = root * 2 + 1;
            if child >= end {
                break;
            }
            if child + 1 < end && slice[child].0 < slice[child + 1].0 {
                child += 1;
            }
            if slice[root].0 >= slice[child].0 {
                break;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = slice.len();
    if len <= 1 {
        return;
    }
    if len <= 16 {
        for i in 1..len {
            let mut j = i;
            while j > 0 && slice[j - 1].0 > slice[j].0 {
                slice.swap(j - 1, j);
                j -= 1;
            }
        }
        return;
    }
    for start in (0..len / 2).rev() {
        sift_down(slice, start, len);
    }
    for end in (1..len).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

impl<'a> CaptureScanner<'a> {
    fn new(
        parent: &'a Compiler,
        root_local_names: &'a [String],
        self_name: Option<&'a str>,
        exclude_name: Option<&'a str>,
        skip_arguments: bool,
    ) -> Self {
        let has_lexical_scopes = parent.lexical_scopes.iter().any(|s| !s.is_empty());
        Self {
            parent,
            has_lexical_scopes,
            root_local_names,
            self_name,
            exclude_name,
            skip_arguments,
            shadow_stack: Vec::new(),
            nested_fn_depth: 0,
            ast_depth: 0,
            aborted: false,
            has_direct_eval: false,
            refs: Vec::new(),
        }
    }

    #[inline]
    fn can_parent_capture(&self, name: &str) -> bool {
        if self.has_lexical_scopes
            && self
                .parent
                .lexical_scopes
                .iter()
                .any(|scope| !scope.is_empty() && scope.contains_key(name))
        {
            return true;
        }
        if self.parent.direct_eval_source {
            return false;
        }
        if self.parent.global_scope {
            self.parent.global_hoisted.contains(name)
        } else {
            self.parent
                .local_slots
                .get(name)
                .is_some_and(|&slot| !self.parent.locals[slot].sloppy_global_fallback)
        }
    }

    #[inline]
    fn push_shadow(&mut self, name: &'a str) {
        if self.can_parent_capture(name) {
            self.shadow_stack.push(name);
        }
    }

    #[inline]
    fn record_ref(&mut self, name: &'a str, written: bool) {
        if name.starts_with("\0\0") || !self.can_parent_capture(name) {
            return;
        }
        if self.self_name == Some(name)
            || self.exclude_name == Some(name)
            || (self.skip_arguments && name == "arguments")
            || self.shadow_stack.contains(&name)
            || self
                .root_local_names
                .binary_search_by(|local| local.as_str().cmp(name))
                .is_ok()
        {
            return;
        }
        if self.refs.len() < 32 {
            if let Some(entry) = self.refs.iter_mut().find(|(existing, _)| *existing == name) {
                entry.1 |= written;
                return;
            }
        }
        self.refs.push((name, written));
    }

    fn push_pattern_shadows(&mut self, pattern: &'a BindingPattern) {
        match pattern {
            BindingPattern::Identifier { name, .. } => self.push_shadow(name),
            BindingPattern::Array { elements, rest, .. } => {
                for element in elements.iter().flatten() {
                    self.push_pattern_shadows(&element.binding);
                }
                if let Some(rest) = rest {
                    self.push_pattern_shadows(rest);
                }
            }
            BindingPattern::Object {
                properties, rest, ..
            } => {
                for property in properties {
                    self.push_pattern_shadows(&property.binding);
                }
                if let Some(rest) = rest {
                    self.push_pattern_shadows(rest);
                }
            }
        }
    }

    fn push_params_shadows(&mut self, params: &'a FunctionParams) {
        for element in &params.positional {
            self.push_pattern_shadows(&element.binding);
        }
        if let Some(rest) = &params.rest {
            self.push_pattern_shadows(rest);
        }
    }

    fn push_block_lexical_shadows(&mut self, stmts: &'a [Stmt]) {
        for stmt in stmts {
            match stmt {
                Stmt::VarDecl {
                    kind, declarations, ..
                } if kind.is_lexical() => {
                    for decl in declarations {
                        self.push_pattern_shadows(&decl.binding);
                    }
                }
                Stmt::ClassDecl { name, .. } | Stmt::FunctionDecl { name, .. } => {
                    self.push_shadow(name);
                }
                _ => {}
            }
        }
    }

    fn push_hoisted_var_shadows(&mut self, stmts: &'a [Stmt], depth: u32) {
        if self.aborted {
            return;
        }
        if depth >= MAX_SCAN_DEPTH {
            self.aborted = true;
            return;
        }
        for stmt in stmts {
            match stmt {
                Stmt::VarDecl {
                    kind: VarKind::Var,
                    declarations,
                    ..
                } => {
                    for decl in declarations {
                        self.push_pattern_shadows(&decl.binding);
                    }
                }
                Stmt::FunctionDecl { name, .. } => {
                    self.push_shadow(name);
                }
                Stmt::Block { body, .. } => self.push_hoisted_var_shadows(body, depth + 1),
                Stmt::If {
                    consequent,
                    alternate,
                    ..
                } => {
                    self.push_hoisted_var_shadows(std::slice::from_ref(consequent), depth + 1);
                    if let Some(alt) = alternate {
                        self.push_hoisted_var_shadows(std::slice::from_ref(alt), depth + 1);
                    }
                }
                Stmt::While { body, .. }
                | Stmt::DoWhile { body, .. }
                | Stmt::Labelled { body, .. }
                | Stmt::With { body, .. } => {
                    self.push_hoisted_var_shadows(std::slice::from_ref(body), depth + 1);
                }
                Stmt::For { init, body, .. } => {
                    if let Some(ForInit::VarDecl {
                        kind: VarKind::Var,
                        declarations,
                        ..
                    }) = init
                    {
                        for decl in declarations {
                            self.push_pattern_shadows(&decl.binding);
                        }
                    }
                    self.push_hoisted_var_shadows(std::slice::from_ref(body), depth + 1);
                }
                Stmt::ForIn { left, body, .. } | Stmt::ForOf { left, body, .. } => {
                    if let ForInLeft::VarDecl {
                        kind: VarKind::Var,
                        binding,
                        ..
                    } = left
                    {
                        self.push_pattern_shadows(binding);
                    }
                    self.push_hoisted_var_shadows(std::slice::from_ref(body), depth + 1);
                }
                Stmt::Switch { cases, .. } => {
                    for case in cases {
                        self.push_hoisted_var_shadows(&case.consequent, depth + 1);
                    }
                }
                Stmt::Try {
                    block,
                    handler,
                    finalizer,
                    ..
                } => {
                    self.push_hoisted_var_shadows(block, depth + 1);
                    if let Some(handler) = handler {
                        self.push_hoisted_var_shadows(&handler.body, depth + 1);
                    }
                    if let Some(finalizer) = finalizer {
                        self.push_hoisted_var_shadows(finalizer, depth + 1);
                    }
                }
                Stmt::Expr(_)
                | Stmt::ClassDecl { .. }
                | Stmt::Return { .. }
                | Stmt::Throw { .. }
                | Stmt::Debugger { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. }
                | Stmt::VarDecl { .. }
                | Stmt::Empty
                | Stmt::ModuleDecl(_) => {}
            }
        }
    }

    fn scan_pattern_exprs(&mut self, pattern: &'a BindingPattern) {
        if self.aborted {
            return;
        }
        match pattern {
            BindingPattern::Identifier { .. } => {}
            BindingPattern::Array { elements, rest, .. } => {
                for element in elements.iter().flatten() {
                    self.scan_pattern_exprs(&element.binding);
                    if let Some(default) = &element.default {
                        self.scan_expr(default);
                    }
                }
                if let Some(rest) = rest {
                    self.scan_pattern_exprs(rest);
                }
            }
            BindingPattern::Object {
                properties, rest, ..
            } => {
                for property in properties {
                    if let ObjectBindingPropertyKey::Computed(key) = &property.key {
                        self.scan_expr(key);
                    }
                    self.scan_pattern_exprs(&property.binding);
                    if let Some(default) = &property.default {
                        self.scan_expr(default);
                    }
                }
                if let Some(rest) = rest {
                    self.scan_pattern_exprs(rest);
                }
            }
        }
    }

    fn scan_params_exprs(&mut self, params: &'a FunctionParams) {
        for element in &params.positional {
            self.scan_pattern_exprs(&element.binding);
            if let Some(default) = &element.default {
                self.scan_expr(default);
            }
        }
        if let Some(rest) = &params.rest {
            self.scan_pattern_exprs(rest);
        }
    }

    fn scan_stmts(&mut self, stmts: &'a [Stmt]) {
        for stmt in stmts {
            if self.aborted {
                return;
            }
            self.scan_stmt(stmt);
        }
    }

    fn scan_block(&mut self, stmts: &'a [Stmt]) {
        let mark = self.shadow_stack.len();
        self.push_block_lexical_shadows(stmts);
        self.scan_stmts(stmts);
        self.shadow_stack.truncate(mark);
    }

    fn scan_stmt(&mut self, stmt: &'a Stmt) {
        if self.aborted {
            return;
        }
        if self.ast_depth >= MAX_SCAN_DEPTH {
            self.aborted = true;
            return;
        }
        self.ast_depth += 1;
        match stmt {
            Stmt::Expr(expr) => self.scan_expr(expr),
            Stmt::Block { body, .. } => self.scan_block(body),
            Stmt::If {
                test,
                consequent,
                alternate,
                ..
            } => {
                self.scan_expr(test);
                self.scan_stmt(consequent);
                if let Some(alt) = alternate {
                    self.scan_stmt(alt);
                }
            }
            Stmt::While { test, body, .. } => {
                self.scan_expr(test);
                self.scan_stmt(body);
            }
            Stmt::DoWhile { body, test, .. } => {
                self.scan_stmt(body);
                self.scan_expr(test);
            }
            Stmt::For {
                init,
                test,
                update,
                body,
                ..
            } => {
                let mark = self.shadow_stack.len();
                match init {
                    Some(ForInit::VarDecl {
                        kind, declarations, ..
                    }) => {
                        if kind.is_lexical() {
                            for decl in declarations {
                                self.push_pattern_shadows(&decl.binding);
                            }
                        }
                        for decl in declarations {
                            self.scan_pattern_exprs(&decl.binding);
                            if let Some(expr) = &decl.init {
                                self.scan_expr(expr);
                            }
                        }
                    }
                    Some(ForInit::Expr(expr)) => self.scan_expr(expr),
                    None => {}
                }
                if let Some(test) = test {
                    self.scan_expr(test);
                }
                if let Some(update) = update {
                    self.scan_expr(update);
                }
                self.scan_stmt(body);
                self.shadow_stack.truncate(mark);
            }
            Stmt::ForIn {
                left, right, body, ..
            }
            | Stmt::ForOf {
                left, right, body, ..
            } => {
                let mark = self.shadow_stack.len();
                match left {
                    ForInLeft::VarDecl {
                        kind,
                        binding,
                        init,
                        ..
                    } => {
                        if kind.is_lexical() {
                            self.push_pattern_shadows(binding);
                        }
                        self.scan_pattern_exprs(binding);
                        if let Some(init) = init {
                            self.scan_expr(init);
                        }
                    }
                    ForInLeft::Target(target) => self.scan_assignment_target(target),
                }
                self.scan_expr(right);
                self.scan_stmt(body);
                self.shadow_stack.truncate(mark);
            }
            Stmt::Switch {
                discriminant,
                cases,
                ..
            } => {
                self.scan_expr(discriminant);
                let mark = self.shadow_stack.len();
                for case in cases {
                    self.push_block_lexical_shadows(&case.consequent);
                }
                for case in cases {
                    if let Some(test) = &case.test {
                        self.scan_expr(test);
                    }
                    self.scan_stmts(&case.consequent);
                }
                self.shadow_stack.truncate(mark);
            }
            Stmt::Try {
                block,
                handler,
                finalizer,
                ..
            } => {
                self.scan_block(block);
                if let Some(handler) = handler {
                    let mark = self.shadow_stack.len();
                    if let Some(param) = &handler.param {
                        self.push_pattern_shadows(param);
                        self.scan_pattern_exprs(param);
                    }
                    self.push_block_lexical_shadows(&handler.body);
                    self.scan_stmts(&handler.body);
                    self.shadow_stack.truncate(mark);
                }
                if let Some(finalizer) = finalizer {
                    self.scan_block(finalizer);
                }
            }
            Stmt::FunctionDecl { params, body, .. } => {
                self.scan_nested_function(None, params, body, false);
            }
            Stmt::ClassDecl { name, body, .. } => {
                self.scan_class(Some(name), body);
            }
            Stmt::Labelled { body, .. } => self.scan_stmt(body),
            Stmt::Return { argument, .. } | Stmt::Throw { argument, .. } => {
                if let Some(expr) = argument {
                    self.scan_expr(expr);
                }
            }
            Stmt::VarDecl { declarations, .. } => {
                for decl in declarations {
                    self.scan_pattern_exprs(&decl.binding);
                    if let Some(init) = &decl.init {
                        self.scan_expr(init);
                    }
                }
            }
            Stmt::With { object, body, .. } => {
                self.scan_expr(object);
                self.scan_stmt(body);
            }
            Stmt::Debugger { .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. }
            | Stmt::Empty
            | Stmt::ModuleDecl(_) => {}
        }
        self.ast_depth -= 1;
    }

    fn scan_nested_function(
        &mut self,
        fn_expr_name: Option<&'a str>,
        params: &'a FunctionParams,
        body: &'a [Stmt],
        lexical_arguments: bool,
    ) {
        let mark = self.shadow_stack.len();
        self.nested_fn_depth += 1;
        if let Some(name) = fn_expr_name {
            self.push_shadow(name);
        }
        if !lexical_arguments {
            self.push_shadow("arguments");
        }
        self.push_params_shadows(params);
        self.scan_params_exprs(params);
        self.push_hoisted_var_shadows(body, self.ast_depth);
        self.push_block_lexical_shadows(body);
        self.scan_stmts(body);
        self.nested_fn_depth -= 1;
        self.shadow_stack.truncate(mark);
    }

    fn scan_class(&mut self, class_name: Option<&'a str>, body: &'a ClassBody) {
        let mark = self.shadow_stack.len();
        if let Some(name) = class_name {
            self.push_shadow(name);
        }
        if let Some(heritage) = &body.heritage {
            self.scan_expr(heritage);
        }
        for element in &body.elements {
            match element {
                ClassElement::Method(member) => {
                    if let ClassMemberKey::Computed(key) = &member.key {
                        self.scan_expr(key);
                    }
                    self.scan_expr(&member.value);
                }
                ClassElement::Field(field) => {
                    if let ClassMemberKey::Computed(key) = &field.key {
                        self.scan_expr(key);
                    }
                    if let Some(init) = &field.initializer {
                        let field_mark = self.shadow_stack.len();
                        self.nested_fn_depth += 1;
                        self.push_shadow("arguments");
                        self.scan_expr(init);
                        self.nested_fn_depth -= 1;
                        self.shadow_stack.truncate(field_mark);
                    }
                }
                ClassElement::StaticBlock(block) => {
                    let block_mark = self.shadow_stack.len();
                    self.nested_fn_depth += 1;
                    self.push_shadow("arguments");
                    self.push_hoisted_var_shadows(&block.body, self.ast_depth);
                    self.push_block_lexical_shadows(&block.body);
                    self.scan_stmts(&block.body);
                    self.nested_fn_depth -= 1;
                    self.shadow_stack.truncate(block_mark);
                }
            }
        }
        self.shadow_stack.truncate(mark);
    }

    fn scan_assignment_target(&mut self, target: &'a AssignmentTarget) {
        if self.aborted {
            return;
        }
        match target {
            AssignmentTarget::Identifier { name, .. } => self.record_ref(name, true),
            AssignmentTarget::Member {
                object, property, ..
            } => {
                self.scan_expr(object);
                if let MemberProperty::Computed(key) = property {
                    self.scan_expr(key);
                }
            }
            AssignmentTarget::CallExpression { call, .. } => self.scan_expr(call),
            AssignmentTarget::ArrayPattern { elements, rest, .. } => {
                for element in elements.iter().flatten() {
                    self.scan_assignment_target(&element.target);
                    if let Some(default) = &element.default {
                        self.scan_expr(default);
                    }
                }
                if let Some(rest) = rest {
                    self.scan_assignment_target(rest);
                }
            }
            AssignmentTarget::ObjectPattern {
                properties, rest, ..
            } => {
                for property in properties {
                    if let qjs_ast::AssignmentTargetPropertyKey::Computed(key) = &property.key {
                        self.scan_expr(key);
                    }
                    self.scan_assignment_target(&property.target);
                    if let Some(default) = &property.default {
                        self.scan_expr(default);
                    }
                }
                if let Some(rest) = rest {
                    self.scan_assignment_target(rest);
                }
            }
        }
    }

    fn scan_expr(&mut self, expr: &'a Expr) {
        if self.aborted {
            return;
        }
        if self.ast_depth >= MAX_SCAN_DEPTH {
            self.aborted = true;
            return;
        }
        self.ast_depth += 1;
        match expr {
            Expr::Identifier { name, .. } => self.record_ref(name, false),
            Expr::Literal(_)
            | Expr::NewTarget { .. }
            | Expr::ImportMeta { .. }
            | Expr::This { .. }
            | Expr::Super { .. } => {}
            Expr::Array { elements, .. } => {
                for element in elements {
                    match element {
                        ArrayElement::Elision => {}
                        ArrayElement::Expr(e) | ArrayElement::Spread(e) => self.scan_expr(e),
                    }
                }
            }
            Expr::Object { properties, .. } => {
                for prop in properties {
                    if let ObjectPropertyKey::Computed(key) = &prop.key {
                        self.scan_expr(key);
                    }
                    self.scan_expr(&prop.value);
                }
            }
            Expr::Sequence { expressions, .. } | Expr::Template { expressions, .. } => {
                for e in expressions {
                    self.scan_expr(e);
                }
            }
            Expr::TaggedTemplate {
                tag, expressions, ..
            } => {
                self.scan_expr(tag);
                for e in expressions {
                    self.scan_expr(e);
                }
            }
            Expr::Unary { op, argument, .. } => {
                if !(*op == UnaryOp::Delete && matches!(argument.as_ref(), Expr::Identifier { .. }))
                {
                    self.scan_expr(argument);
                }
            }
            Expr::Binary { left, right, .. } => {
                self.scan_expr(left);
                self.scan_expr(right);
            }
            Expr::Conditional {
                test,
                consequent,
                alternate,
                ..
            } => {
                self.scan_expr(test);
                self.scan_expr(consequent);
                self.scan_expr(alternate);
            }
            Expr::Assignment { target, value, .. } => {
                self.scan_assignment_target(target);
                self.scan_expr(value);
            }
            Expr::Update { target, .. } => self.scan_assignment_target(target),
            Expr::Call {
                callee, arguments, ..
            } => {
                if self.nested_fn_depth == 0
                    && matches!(callee.as_ref(), Expr::Identifier { name, .. } if name == "eval")
                {
                    self.has_direct_eval = true;
                }
                self.scan_expr(callee);
                for arg in arguments {
                    match arg {
                        CallArgument::Expr(e) | CallArgument::Spread(e) => self.scan_expr(e),
                    }
                }
            }
            Expr::OptionalCall {
                callee, arguments, ..
            }
            | Expr::New {
                callee, arguments, ..
            } => {
                self.scan_expr(callee);
                for arg in arguments {
                    match arg {
                        CallArgument::Expr(e) | CallArgument::Spread(e) => self.scan_expr(e),
                    }
                }
            }
            Expr::Function {
                name,
                params,
                body,
                lexical_arguments,
                ..
            } => {
                self.scan_nested_function(name.as_deref(), params, body, *lexical_arguments);
            }
            Expr::Await { argument, .. } => self.scan_expr(argument),
            Expr::Yield { argument, .. } => {
                if let Some(arg) = argument {
                    self.scan_expr(arg);
                }
            }
            Expr::Class { name, body, .. } => self.scan_class(name.as_deref(), body),
            Expr::Member {
                object, property, ..
            }
            | Expr::OptionalMember {
                object, property, ..
            } => {
                self.scan_expr(object);
                if let MemberProperty::Computed(key) = property {
                    self.scan_expr(key);
                }
            }
            Expr::PrivateIn { object, .. } => self.scan_expr(object),
            Expr::ImportCall {
                specifier, options, ..
            } => {
                self.scan_expr(specifier);
                if let Some(options) = options {
                    self.scan_expr(options);
                }
            }
        }
        self.ast_depth -= 1;
    }

    fn finish(mut self) -> Vec<LexicalCapture> {
        if self.aborted || self.refs.is_empty() {
            return Vec::new();
        }
        // Sort alphabetically by identifier name to match `global_names` order
        // from `active_lexical_captures`, merging any duplicates.
        sort_refs(&mut self.refs);
        let mut captures: Vec<LexicalCapture> = Vec::with_capacity(self.refs.len().min(16));
        let mut i = 0;
        while i < self.refs.len() {
            let name = self.refs[i].0;
            let mut written = self.refs[i].1;
            i += 1;
            while i < self.refs.len() && self.refs[i].0 == name {
                written |= self.refs[i].1;
                i += 1;
            }
            let read_only_global = !written && !self.has_direct_eval;
            if let Some(slot) = self
                .parent
                .resolve_active_capture_slot(name, read_only_global)
                && !captures.iter().any(|existing| existing.slot == slot)
            {
                captures.push(LexicalCapture {
                    name: name.to_owned(),
                    storage_name: self.parent.locals[slot].name.clone(),
                    slot,
                });
            }
        }
        captures
    }
}

#[cfg(test)]
thread_local! {
    static FALLBACK_COMPILES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(in crate::bytecode) fn record_prescan_fallback() {
    FALLBACK_COMPILES.with(|c| c.set(c.get() + 1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval;

    fn reset_fallbacks() {
        FALLBACK_COMPILES.with(|c| c.set(0));
    }

    fn fallback_count() -> usize {
        FALLBACK_COMPILES.with(std::cell::Cell::get)
    }

    #[test]
    fn single_pass_sibling_global_functions_and_deep_closures() {
        let src = r#"
            function helper(x) { return x + 1; }
            function caller(a) { return helper(a) * 2; }
            function makeDeep(x) {
                let y = 10;
                return function f1(a) {
                    const z = 100;
                    return function f2(b) {
                        return function f3(c) {
                            return helper(x + y + z + a + b + c);
                        };
                    };
                };
            }
            caller(5) + makeDeep(1)(2)(3)(4);
        "#;
        reset_fallbacks();
        let val = eval(src).expect("should evaluate");
        assert_eq!(fallback_count(), 0, "expected 0 prescan fallbacks");
        assert_eq!(val.as_number(), Some(12.0 + 121.0));
    }

    #[test]
    fn single_pass_class_methods_fields_and_static_blocks() {
        let src = r#"
            function base(n) { return n * 10; }
            const factor = 3;
            class Box {
                v = base(factor);
                static s = 0;
                static { this.s = base(2); }
                get(delta) { return this.v + Box.s + delta; }
            }
            new Box().get(7);
        "#;
        reset_fallbacks();
        let val = eval(src).expect("should evaluate");
        assert_eq!(fallback_count(), 0, "expected 0 prescan fallbacks");
        assert_eq!(val.as_number(), Some(57.0));
    }

    #[test]
    fn single_pass_block_shadowing_and_grandchild_global_write() {
        let src = r#"
            var g = 1;
            let outer = 99;
            function shadowed() {
                { let outer = 5; return outer; }
            }
            function writerParent() {
                function innerWrite() { g = 42; }
                innerWrite();
                return g;
            }
            shadowed() + writerParent() + outer;
        "#;
        reset_fallbacks();
        let val = eval(src).expect("should evaluate");
        assert_eq!(fallback_count(), 0, "expected 0 prescan fallbacks");
        assert_eq!(val.as_number(), Some(5.0 + 42.0 + 99.0));
    }

    #[test]
    fn exotic_fallback_cases_preserve_exact_semantics() {
        let src = r#"
            let x = 10;
            function paramDefault(a = x) {
                var x = 20;
                return a + x;
            }
            function arrowArgs() {
                const f = () => arguments[0] + arguments[1];
                return f();
            }
            function withEval() {
                eval("var g = 7");
                return g;
            }
            paramDefault() + arrowArgs(3, 4) + withEval();
        "#;
        let val = eval(src).expect("should evaluate");
        assert_eq!(val.as_number(), Some(30.0 + 7.0 + 7.0));
    }
}
