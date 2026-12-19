//! Source Text Module Record construction.
//!
//! Parses a module's source under the Module goal and collects its import and
//! export entries, mirroring the static-semantics tables of ECMAScript 16.2.1.3
//! (`ImportEntries`, `ExportEntries` split into local / indirect / star). The
//! module body is also rewritten into a plain [`Script`] whose `import`/`export`
//! wrappers are stripped, so the existing global-scope compiler can lower it.

use qjs_ast::{
    DefaultExport, ExportDecl, ImportAttributes, ImportSpecifier, ModuleDecl, ModuleExportName,
    Script, Stmt, VarKind,
};

use crate::JsString;

/// The synthetic local-binding name holding a module's default export. It is
/// not a valid identifier, so it never collides with a user binding.
pub(crate) const DEFAULT_BINDING: &str = qjs_ast::DEFAULT_EXPORT_BINDING;
pub(super) const NAMESPACE_BINDING: &str = "*namespace*";

fn export_name_to_js(name: &ModuleExportName) -> JsString {
    match name {
        ModuleExportName::Identifier(ident) => JsString::from_utf8_str(ident),
        ModuleExportName::String(literal) => JsString::from_lexer_wtf16(literal),
    }
}

/// An `import` entry: a local binding fed from another module.
#[derive(Clone, Debug)]
pub(super) struct ImportEntry {
    /// The module request the binding is imported from.
    pub(super) module_request: ModuleRequest,
    /// The name imported from that module, or [`ImportName::Namespace`] for a
    /// namespace import (`import * as ns`).
    pub(super) import_name: ImportName,
    /// The local binding name introduced in this module.
    pub(super) local_name: String,
}

/// What an import binds: a single named export, the default export, or the whole
/// namespace object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ImportName {
    /// A named (or default) export, by its export name.
    Named(JsString),
    /// `import * as ns` — the module namespace object.
    Namespace,
}

/// A local export entry (`export {x}`, `export const x`, `export default ...`).
#[derive(Clone, Debug)]
pub(super) struct LocalExportEntry {
    /// The name the binding is exported under.
    pub(super) export_name: JsString,
    /// The local binding name within this module.
    pub(super) local_name: String,
}

/// An indirect (re-)export entry (`export {x} from "m"`,
/// `export * as ns from "m"`).
#[derive(Clone, Debug)]
pub(super) struct IndirectExportEntry {
    /// The name this module exports the binding under.
    pub(super) export_name: JsString,
    /// The module specifier the binding comes from.
    pub(super) module_request: JsString,
    /// The name within the target module, or [`ImportName::Namespace`] for
    /// `export * as ns from`.
    pub(super) import_name: ImportName,
}

/// The host module type selected by static import attributes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum ModuleKind {
    SourceText,
    Bytes,
    Json,
    Text,
}

impl ModuleKind {
    pub(super) fn from_type(module_type: Option<&str>) -> Self {
        match module_type {
            Some("bytes") => Self::Bytes,
            Some("json") => Self::Json,
            Some("text") => Self::Text,
            _ => Self::SourceText,
        }
    }

    pub(super) fn cache_key(self, resolved_key: &str) -> String {
        match self {
            Self::SourceText => resolved_key.to_owned(),
            Self::Bytes => format!("{resolved_key}\0bytes"),
            Self::Json => format!("{resolved_key}\0json"),
            Self::Text => format!("{resolved_key}\0text"),
        }
    }
}

/// A module request plus its selected module kind.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(super) struct ModuleRequest {
    pub(super) specifier: JsString,
    pub(super) kind: ModuleKind,
}

impl ModuleRequest {
    pub(super) fn source_text(specifier: JsString) -> Self {
        Self {
            specifier,
            kind: ModuleKind::SourceText,
        }
    }

    pub(super) fn from_import_attributes(
        specifier: JsString,
        attributes: &ImportAttributes,
    ) -> Self {
        Self {
            specifier,
            kind: ModuleKind::from_type(attributes.module_type.as_deref()),
        }
    }
}

/// The collected static entries of a Source Text Module Record.
pub(super) struct ModuleRecord {
    /// Distinct module specifiers this module imports/re-exports from.
    pub(super) requested_modules: Vec<ModuleRequest>,
    pub(super) import_entries: Vec<ImportEntry>,
    pub(super) local_exports: Vec<LocalExportEntry>,
    pub(super) indirect_exports: Vec<IndirectExportEntry>,
    /// Specifiers of bare `export * from "m"` star re-exports.
    pub(super) star_exports: Vec<JsString>,
    /// The module body with import/export wrappers stripped, ready to compile.
    pub(super) body: Script,
}

/// Parses `source` under the Module goal under an optional caller stack window.
pub(super) fn build_record_with_stack_window(
    source: &str,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<ModuleRecord, qjs_parser::ParseError> {
    let script = qjs_parser::parse_with_options(
        source,
        qjs_parser::ParseOptions {
            mode: qjs_parser::ParseMode::Module,
            stack_window,
        },
    )?;
    let mut record = ModuleRecord {
        requested_modules: Vec::new(),
        import_entries: Vec::new(),
        local_exports: Vec::new(),
        indirect_exports: Vec::new(),
        star_exports: Vec::new(),
        body: Script {
            body: Vec::new(),
            source: script.source.clone(),
            source_is_wtf16: script.source_is_wtf16,
        },
    };
    for mut stmt in script.body {
        if let Stmt::ModuleDecl(decl) = &mut stmt {
            let decl = std::mem::replace(
                decl,
                ModuleDecl::Export(ExportDecl::Named {
                    specifiers: Vec::new(),
                    source: None,
                    span: qjs_ast::Span::new(0, 0),
                }),
            );
            match decl {
                ModuleDecl::Import(import) => {
                    let request = ModuleRequest::from_import_attributes(
                        JsString::from_lexer_wtf16(&import.source),
                        &import.attributes,
                    );
                    record.request(request.clone());
                    for specifier in import.specifiers {
                        record.collect_import(request.clone(), specifier);
                    }
                }
                ModuleDecl::Export(export) => {
                    record.collect_export(export);
                }
            }
        } else {
            record.body.body.push(stmt);
        }
    }
    Ok(record)
}

impl ModuleRecord {
    fn request(&mut self, request: ModuleRequest) {
        if !self.requested_modules.iter().any(|m| m == &request) {
            self.requested_modules.push(request);
        }
    }

    fn collect_import(&mut self, module_request: ModuleRequest, specifier: ImportSpecifier) {
        let (local_name, import_name) = match specifier {
            ImportSpecifier::Default { local, .. } => {
                (local, ImportName::Named(JsString::from("default")))
            }
            ImportSpecifier::Namespace { local, .. } => (local, ImportName::Namespace),
            ImportSpecifier::Named {
                imported, local, ..
            } => (local, ImportName::Named(export_name_to_js(&imported))),
        };
        self.import_entries.push(ImportEntry {
            module_request,
            import_name,
            local_name,
        });
    }

    fn collect_export(&mut self, export: ExportDecl) {
        match export {
            ExportDecl::Named {
                specifiers, source, ..
            } => {
                if let Some(source) = source {
                    let source = JsString::from_lexer_wtf16(&source);
                    self.request(ModuleRequest::source_text(source.clone()));
                    for specifier in specifiers {
                        self.indirect_exports.push(IndirectExportEntry {
                            export_name: export_name_to_js(&specifier.exported),
                            module_request: source.clone(),
                            import_name: ImportName::Named(export_name_to_js(&specifier.local)),
                        });
                    }
                } else {
                    for specifier in specifiers {
                        self.local_exports.push(LocalExportEntry {
                            export_name: export_name_to_js(&specifier.exported),
                            local_name: specifier.local.as_str().to_owned(),
                        });
                    }
                }
            }
            ExportDecl::All {
                exported, source, ..
            } => {
                let source = JsString::from_lexer_wtf16(&source);
                self.request(ModuleRequest::source_text(source.clone()));
                match exported {
                    Some(name) => self.indirect_exports.push(IndirectExportEntry {
                        export_name: export_name_to_js(&name),
                        module_request: source,
                        import_name: ImportName::Namespace,
                    }),
                    None => self.star_exports.push(source),
                }
            }
            ExportDecl::Default { declaration, span } => {
                self.local_exports.push(LocalExportEntry {
                    export_name: JsString::from("default"),
                    local_name: default_export_local_name(&declaration),
                });
                self.body
                    .body
                    .extend(default_export_stmts(declaration, span));
            }
            ExportDecl::Declaration { declaration, .. } => {
                for name in declared_names(&declaration) {
                    self.local_exports.push(LocalExportEntry {
                        export_name: JsString::from_utf8_str(&name),
                        local_name: name,
                    });
                }
                self.body.body.push(*declaration);
            }
        }
    }
}

fn default_export_local_name(declaration: &DefaultExport) -> String {
    match declaration {
        DefaultExport::Declaration(stmt) => match stmt.as_ref() {
            Stmt::FunctionDecl { name, .. } | Stmt::ClassDecl { name, .. } => name.clone(),
            _ => DEFAULT_BINDING.to_owned(),
        },
        DefaultExport::Expression(_) => DEFAULT_BINDING.to_owned(),
    }
}

/// Lowers `export default <decl|expr>` to top-level statements that create the
/// exported `*default*` binding. Named declarations keep their own module-scope
/// binding and then initialize `*default*` from it.
fn default_export_stmts(declaration: DefaultExport, span: qjs_ast::Span) -> Vec<Stmt> {
    match declaration {
        DefaultExport::Declaration(stmt) => default_declaration_export_stmts(*stmt, span),
        DefaultExport::Expression(expr) => {
            vec![default_binding_stmt(default_export_expr(expr), span)]
        }
    }
}

fn default_declaration_export_stmts(stmt: Stmt, span: qjs_ast::Span) -> Vec<Stmt> {
    match stmt {
        Stmt::FunctionDecl { ref name, .. } if name == DEFAULT_BINDING => vec![stmt],
        Stmt::FunctionDecl { ref name, .. } | Stmt::ClassDecl { ref name, .. } => {
            let init = qjs_ast::Expr::Identifier {
                name: name.clone(),
                span,
            };
            vec![stmt, default_binding_stmt(init, span)]
        }
        other => vec![default_binding_stmt(stmt_to_expr(other, span), span)],
    }
}

fn default_binding_stmt(init: qjs_ast::Expr, span: qjs_ast::Span) -> Stmt {
    use qjs_ast::VarDeclarator;
    Stmt::VarDecl {
        kind: VarKind::Const,
        declarations: vec![VarDeclarator {
            binding: qjs_ast::BindingPattern::Identifier {
                name: DEFAULT_BINDING.to_owned(),
                span,
            },
            init: Some(init),
            span,
        }],
        span,
    }
}

/// Applies default-export name inference to anonymous function/class
/// expressions before lowering through the synthetic local binding.
fn default_export_expr(mut expr: qjs_ast::Expr) -> qjs_ast::Expr {
    use qjs_ast::Expr;
    match &mut expr {
        Expr::Function { name, .. } if name.is_none() => {
            *name = Some("default".to_owned());
        }
        Expr::Class { name, .. } if name.is_none() => {
            *name = Some("default".to_owned());
        }
        _ => {}
    }
    expr
}

/// Converts a `function`/`class` declaration used as `export default` into the
/// equivalent expression value.
fn stmt_to_expr(mut stmt: Stmt, span: qjs_ast::Span) -> qjs_ast::Expr {
    use qjs_ast::Expr;
    match &mut stmt {
        Stmt::FunctionDecl {
            name,
            params,
            body,
            is_async,
            is_generator,
            span,
        } => Expr::Function {
            name: Some(std::mem::take(name)),
            params: std::mem::replace(params, qjs_ast::FunctionParams::new(Vec::new(), None)),
            body: std::mem::take(body),
            constructable: !*is_async && !*is_generator,
            lexical_this: false,
            lexical_arguments: false,
            is_generator: *is_generator,
            is_async: *is_async,
            span: *span,
        },
        Stmt::ClassDecl { name, body, span } => Expr::Class {
            name: Some(std::mem::take(name)),
            body: std::mem::replace(
                body,
                qjs_ast::ClassBody {
                    heritage: None,
                    elements: Vec::new(),
                    span: *span,
                },
            ),
            span: *span,
        },
        // A non-declaration default (already handled as an expression) cannot
        // reach here; fall back to `undefined` defensively.
        _ => Expr::Identifier {
            name: "undefined".to_owned(),
            span,
        },
    }
}

/// The bound names of an exported declaration (`export var/let/const/function/
/// class`).
fn declared_names(stmt: &Stmt) -> Vec<String> {
    match stmt {
        Stmt::VarDecl { declarations, .. } => declarations
            .iter()
            .flat_map(|declaration| declaration.binding.names())
            .collect(),
        Stmt::FunctionDecl { name, .. } | Stmt::ClassDecl { name, .. } => vec![name.clone()],
        _ => Vec::new(),
    }
}
