//! Lowering from the oxc AST to the ts-lite AST.
//!
//! This is where syntax that ts-lite rejects is reported: features that are
//! unsupported by design get `TSL1xxx` codes, features that are planned but
//! not implemented yet get [`codes::NOT_IMPLEMENTED`].

mod class;
mod declarations;
mod expr;
mod function;
mod jsx;
mod module;
mod names;
mod pattern;
mod proto;
mod stmt;
mod types;

use tsl_diagnostics::{codes, Diagnostic, Diagnostics, FileId, Span};

use crate::ast::*;

pub(crate) struct Lowerer {
    file: FileId,
    pub(crate) diags: Diagnostics,
    /// Names listed in `export { ... }`.
    export_names: Vec<String>,
    /// The qualified name of the namespace being lowered (empty outside).
    ns: String,
    namespaces: Vec<String>,
    stmt_ns: Vec<(usize, String)>,
    ns_exports: Vec<String>,
    /// Classes declared inside functions and blocks, hoisted to module
    /// items in a namespace of their own per function body.
    hoisted: Vec<Item>,
    local_ns: Option<String>,
    local_count: usize,
    default_exports: Vec<(String, String)>,
    /// Overload signatures waiting for their implementation, by name.
    overloads: Vec<(String, OverloadSig)>,
    /// Lowering the body of a prototype method (`FnDecl::proto`): `this`
    /// (also in arrow functions inside) reads its parameter `this`.
    this_param: bool,
    /// `X.prototype.m = f;` at the top level: `f`, `X`, `m` and the span.
    proto_aliases: Vec<(String, String, String, oxc_span::Span)>,
    /// Offsets of the `void` that stands for `keyof` in a value-level
    /// mapped expression (see `mapped_rewrites`).
    pub(crate) mapped_keyof: Vec<u32>,
    /// The variables of enclosing functions each local class uses, by the
    /// class's start offset (see `local_class_captures`).
    class_captures: std::collections::HashMap<u32, Vec<String>>,
    /// Lowering a declaration file (`.d.ts`): every declaration is ambient.
    pub(crate) ambient_file: bool,
    /// The module's `file:` URL (`import.meta.url`).
    pub(crate) module_url: String,
    /// Depth of `declare namespace` / `declare module` blocks being lowered.
    declare_depth: u32,
    /// Lowering the members of an ambient class.
    ambient_class: bool,
    /// Signatures of ambient functions (`declare function f(): T;`) waiting
    /// for the end of their overload group: the name, whether exported, and
    /// the signature (see `flush_ambient_fns`).
    ambient_fns: Vec<(Ident, bool, OverloadSig)>,
    /// See `Module::ambient_modules`.
    ambient_modules: Vec<(String, String)>,
    /// See `Module::augmentations`.
    augmentations: Vec<(String, String)>,
    /// Import types (`import("m").T`) are references through a hidden
    /// namespace import of the module: the module namespace importing,
    /// the specifier, the alias and the span of the first use.
    import_types: Vec<(String, String, String, Span)>,
    /// The type `this` denotes in the class or interface being lowered:
    /// the class or interface itself (`this` types are not polymorphic).
    this_type: Option<TypeExpr>,
    /// tsconfig `jsxImportSource`: JSX element types come from its
    /// `jsx-runtime` module (see `jsx_element_type`).
    pub(crate) jsx_import_source: Option<String>,
    /// The file has top-level imports or exports (it is a module, not a
    /// script).
    module_file: bool,
}

impl Lowerer {
    pub(crate) fn new(file: FileId) -> Self {
        Self {
            file,
            diags: Diagnostics::new(),
            export_names: Vec::new(),
            ns: String::new(),
            namespaces: Vec::new(),
            stmt_ns: Vec::new(),
            ns_exports: Vec::new(),
            hoisted: Vec::new(),
            local_ns: None,
            local_count: 0,
            default_exports: Vec::new(),
            overloads: Vec::new(),
            this_param: false,
            proto_aliases: Vec::new(),
            mapped_keyof: Vec::new(),
            class_captures: std::collections::HashMap::new(),
            ambient_file: false,
            module_url: String::new(),
            declare_depth: 0,
            ambient_class: false,
            ambient_fns: Vec::new(),
            ambient_modules: Vec::new(),
            augmentations: Vec::new(),
            import_types: Vec::new(),
            this_type: None,
            jsx_import_source: None,
            module_file: false,
        }
    }

    fn span(&self, s: oxc_span::Span) -> Span {
        Span::new(self.file, s.start, s.end)
    }

    fn not_implemented_at(&mut self, what: &str, span: Span) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!("{what} is not implemented yet"),
            )
            .with_span(span),
        );
    }

    fn not_implemented(&mut self, what: &str, s: oxc_span::Span) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!("{what} is not implemented yet"),
            )
            .with_span(self.span(s)),
        );
    }

    fn unsupported(&mut self, code: &'static str, msg: &str, help: &str, s: oxc_span::Span) {
        self.diags.push(
            Diagnostic::error(code, msg.to_string())
                .with_span(self.span(s))
                .with_help(help.to_string()),
        );
    }

    fn ident(&self, name: &str, s: oxc_span::Span) -> Ident {
        Ident {
            name: name.to_string(),
            span: self.span(s),
        }
    }
}

trait IntoOxcSpan {
    fn into_oxc(self) -> oxc_span::Span;
}

impl IntoOxcSpan for Span {
    fn into_oxc(self) -> oxc_span::Span {
        oxc_span::Span::new(self.start, self.end)
    }
}
