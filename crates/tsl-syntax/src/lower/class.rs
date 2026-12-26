//! Classes, interfaces, enums and type aliases.

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{
    codes,
    names::{getter, setter},
    Diagnostic,
};

use super::{names::access, IntoOxcSpan, Lowerer};
use crate::ast::*;

/// The type `Name<T, U>` of a class or interface declared with type
/// parameters `T, U`.
fn self_type(name: &Ident, type_params: &[TypeParam]) -> TypeExpr {
    if type_params.is_empty() {
        return TypeExpr::Named(name.clone());
    }
    TypeExpr::Generic {
        name: name.clone(),
        args: type_params
            .iter()
            .map(|p| TypeExpr::Named(p.name.clone()))
            .collect(),
        span: name.span,
    }
}

/// For each class declared inside a function (or a block), by its start
/// offset: the names it uses that are variables of an enclosing function or
/// block (not of the module), which it captures (`ClassDecl::captures`).
/// Scopes are approximated by function: a name declared anywhere in an
/// enclosing function counts (the checker binds only those visible at the
/// class declaration).
pub(super) fn local_class_captures(
    program: &o::Program<'_>,
) -> std::collections::HashMap<u32, Vec<String>> {
    use std::collections::{HashMap, HashSet};

    use oxc_ast_visit::Visit;
    struct Scopes {
        /// Names declared in each enclosing function; the first entry holds
        /// those declared in blocks at the top level.
        stack: Vec<HashSet<String>>,
        /// Nesting depth of blocks at the top level.
        top_blocks: usize,
        out: HashMap<u32, Vec<String>>,
    }
    impl Scopes {
        fn in_function(&mut self, f: impl FnOnce(&mut Self)) {
            self.stack.push(HashSet::new());
            let saved = std::mem::replace(&mut self.top_blocks, 1);
            f(self);
            self.top_blocks = saved;
            self.stack.pop();
        }
    }
    impl<'a> Visit<'a> for Scopes {
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            if self.top_blocks > 0 {
                self.stack
                    .last_mut()
                    .expect("scope")
                    .insert(it.name.to_string());
            }
        }
        fn visit_block_statement(&mut self, it: &o::BlockStatement<'a>) {
            self.top_blocks += 1;
            oxc_ast_visit::walk::walk_block_statement(self, it);
            self.top_blocks -= 1;
        }
        fn visit_function(&mut self, it: &o::Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
            if let Some(id) = &it.id {
                self.visit_binding_identifier(id);
            }
            self.in_function(|this| {
                this.visit_formal_parameters(&it.params);
                if let Some(body) = &it.body {
                    this.visit_function_body(body);
                }
            });
            let _ = flags;
        }
        fn visit_arrow_function_expression(&mut self, it: &o::ArrowFunctionExpression<'a>) {
            self.in_function(|this| {
                this.visit_formal_parameters(&it.params);
                this.visit_arrow_function_body(&it.body);
            });
        }
        fn visit_class(&mut self, it: &o::Class<'a>) {
            if let Some(id) = &it.id {
                self.visit_binding_identifier(id);
            }
            if self.top_blocks > 0 {
                let (uses, _) = free_names(it);
                let captures = uses
                    .into_iter()
                    .filter(|n| self.stack.iter().any(|s| s.contains(n)))
                    .collect();
                self.out.insert(it.span.start, captures);
            }
            // Its members are functions of their own.
            self.in_function(|this| {
                this.top_blocks = 0;
                oxc_ast_visit::walk::walk_class(this, it);
            });
        }
    }
    let mut s = Scopes {
        stack: vec![HashSet::new()],
        top_blocks: 0,
        out: HashMap::new(),
    };
    s.visit_program(program);
    s.out
}

/// The names a class refers to (and assigns to) and does not declare inside
/// itself.
fn free_names(c: &o::Class<'_>) -> (Vec<String>, Vec<String>) {
    use oxc_ast_visit::Visit;
    #[derive(Default)]
    struct Names {
        refs: Vec<String>,
        assigns: Vec<String>,
        bound: std::collections::HashSet<String>,
    }
    impl<'a> Visit<'a> for Names {
        fn visit_identifier_reference(&mut self, it: &o::IdentifierReference<'a>) {
            self.refs.push(it.name.to_string());
        }
        fn visit_simple_assignment_target(&mut self, it: &o::SimpleAssignmentTarget<'a>) {
            if let o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = it {
                self.assigns.push(id.name.to_string());
            }
            oxc_ast_visit::walk::walk_simple_assignment_target(self, it);
        }
        fn visit_binding_identifier(&mut self, it: &o::BindingIdentifier<'a>) {
            self.bound.insert(it.name.to_string());
        }
    }
    let mut n = Names::default();
    n.visit_class(c);
    let mut uses: Vec<String> = n
        .refs
        .into_iter()
        .filter(|r| !n.bound.contains(r))
        .collect();
    uses.sort();
    uses.dedup();
    let mut assigns: Vec<String> = n
        .assigns
        .into_iter()
        .filter(|r| !n.bound.contains(r))
        .collect();
    assigns.sort();
    assigns.dedup();
    (uses, assigns)
}

/// The members of a class body, collected by `Lowerer::class_named`.
#[derive(Default)]
struct ClassMembers {
    fields: Vec<FieldDecl>,
    methods: Vec<MethodDecl>,
    /// Method overload signatures waiting for their implementation: name,
    /// whether static, and the signature.
    method_overloads: Vec<(String, bool, OverloadSig)>,
    /// Constructor overload signatures waiting for the implementation.
    ctor_overloads: Vec<OverloadSig>,
    ctor: Option<CtorDecl>,
    /// `static { ... }` blocks with the number of fields declared before each.
    static_blocks: Vec<(usize, Block)>,
}

impl Lowerer {
    /// An interface; one with only an index signature (`interface D {
    /// [k: string]: T }`) is the type alias `type D = Record<string, T>`.
    pub(super) fn interface(&mut self, d: &o::TSInterfaceDeclaration<'_>) -> Option<Item> {
        let type_params = self.type_params(d.type_parameters.as_deref())?;
        if let ([o::TSSignature::TSIndexSignature(sig)], true) =
            (d.body.body.as_slice(), d.extends.is_empty())
        {
            let key = self.type_expr(&sig.parameter.type_annotation.type_annotation)?;
            let value = self.type_expr(&sig.type_annotation.type_annotation)?;
            let span = self.span(d.span);
            return Some(Item::TypeAlias {
                name: self.ident(d.id.name.as_str(), d.id.span),
                type_params,
                ty: TypeExpr::Generic {
                    name: Ident::prelude("Record", span),
                    args: vec![key, value],
                    span,
                },
                span,
            });
        }
        // An interface of only a call signature is a function type.
        if let ([o::TSSignature::TSCallSignatureDeclaration(c)], true) =
            (d.body.body.as_slice(), d.extends.is_empty())
        {
            let ty = self.call_signature(c)?;
            return Some(Item::TypeAlias {
                name: self.ident(d.id.name.as_str(), d.id.span),
                type_params,
                ty,
                span: self.span(d.span),
            });
        }
        // `interface A extends Array<T> {}`: an array type (the way to
        // name a recursive one, `JSX.Element`'s).
        let array_of = match (d.body.body.as_slice(), d.extends.as_slice()) {
            ([], [h]) if matches!(&h.type_name, o::TSTypeName::IdentifierReference(r) if r.name == "Array") => {
                h.type_arguments.as_deref().filter(|a| a.params.len() == 1)
            }
            _ => None,
        };
        if let Some(args) = array_of {
            let elem = self.type_expr(&args.params[0])?;
            let span = self.span(d.span);
            return Some(Item::TypeAlias {
                name: self.ident(d.id.name.as_str(), d.id.span),
                type_params,
                ty: TypeExpr::Array(Box::new(elem), span),
                span,
            });
        }
        let mut extends = Vec::new();
        for h in &d.extends {
            match &h.type_name {
                o::TSTypeName::IdentifierReference(r) => {
                    let args = self.type_args(h.type_arguments.as_deref())?;
                    extends.push((self.ident(r.name.as_str(), r.span), args))
                }
                _ => {
                    self.not_implemented("this `extends` clause", h.span);
                    return None;
                }
            }
        }
        let name = self.ident(d.id.name.as_str(), d.id.span);
        let outer = self.this_type.replace(self_type(&name, &type_params));
        let members = self.member_sigs(&d.body.body);
        self.this_type = outer;
        let members = members?;
        // (A string index signature with other members, in a declaration.)
        let index = if self.is_ambient(false) {
            d.body.body.iter().find_map(|s| match s {
                o::TSSignature::TSIndexSignature(sig)
                    if matches!(
                        sig.parameter.type_annotation.type_annotation,
                        o::TSType::TSStringKeyword(_)
                    ) =>
                {
                    self.type_expr(&sig.type_annotation.type_annotation)
                }
                _ => None,
            })
        } else {
            None
        };
        Some(Item::Interface(InterfaceDecl {
            name,
            type_params,
            extends,
            members,
            index,
            span: self.span(d.span),
        }))
    }

    pub(super) fn enum_decl(
        &mut self,
        d: &o::TSEnumDeclaration<'_>,
        exported: bool,
    ) -> Option<EnumDecl> {
        let mut members = Vec::new();
        let mut ok = true;
        for m in &d.body.members {
            let name = match &m.id {
                o::TSEnumMemberName::Identifier(i) => self.ident(i.name.as_str(), i.span),
                o::TSEnumMemberName::String(s) | o::TSEnumMemberName::ComputedString(s) => {
                    self.ident(s.value.as_str().unwrap_or_default(), s.span)
                }
                o::TSEnumMemberName::ComputedTemplateString(t) => {
                    self.not_implemented("template literal enum member names", t.span);
                    ok = false;
                    continue;
                }
            };
            let init = match &m.initializer {
                Some(e) => match self.expr(e) {
                    Some(e) => Some(e),
                    None => {
                        ok = false;
                        continue;
                    }
                },
                None => None,
            };
            members.push((name, init));
        }
        ok.then(|| EnumDecl {
            name: self.ident(d.id.name.as_str(), d.id.span),
            members,
            exported,
            span: self.span(d.span),
        })
    }

    pub(super) fn type_alias(&mut self, d: &o::TSTypeAliasDeclaration<'_>) -> Option<Item> {
        let type_params = self.type_params(d.type_parameters.as_deref())?;
        let ty = self.type_expr(&d.type_annotation)?;
        Some(Item::TypeAlias {
            name: self.ident(d.id.name.as_str(), d.id.span),
            type_params,
            ty,
            span: self.span(d.span),
        })
    }

    pub(super) fn class(&mut self, c: &o::Class<'_>, exported: bool) -> Option<ClassDecl> {
        self.class_named(c, exported, None)
    }

    /// `const name = class { ... }` (a single declarator), as the class.
    pub(super) fn class_binding<'b>(
        &self,
        d: &'b o::VariableDeclaration<'b>,
    ) -> Option<(Ident, &'b o::Class<'b>)> {
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        let (o::BindingPattern::BindingIdentifier(id), Some(o::Expression::ClassExpression(c))) =
            (&decl.id, &decl.init)
        else {
            return None;
        };
        (d.kind == o::VariableDeclarationKind::Const && decl.type_annotation.is_none())
            .then(|| (self.ident(id.name.as_str(), id.span), &**c))
    }

    /// Hoists a type alias declared inside a function or block into
    /// `self.hoisted` and returns a `LocalType` statement binding it.
    pub(super) fn local_type(&mut self, item: Item) -> StmtKind {
        let Item::TypeAlias {
            name,
            type_params,
            ty,
            span,
        } = item
        else {
            unreachable!("a type alias")
        };
        self.local_count += 1;
        let qualified = if self.ns.is_empty() {
            format!("#type#{}#{}", self.local_count, name.name)
        } else {
            format!("{}.#type#{}#{}", self.ns, self.local_count, name.name)
        };
        self.hoisted.push(Item::TypeAlias {
            name: Ident {
                name: qualified.clone(),
                span: name.span,
            },
            type_params,
            ty,
            span,
        });
        StmtKind::LocalType { name, qualified }
    }

    /// A class declared inside a function or block: hoisted to a module
    /// item in this function body's own namespace.
    pub(super) fn local_class(
        &mut self,
        c: &o::Class<'_>,
        name: Option<Ident>,
    ) -> Option<StmtKind> {
        let ns = match &self.local_ns {
            Some(ns) => ns.clone(),
            None => {
                self.local_count += 1;
                let ns = if self.ns.is_empty() {
                    format!("#local{}", self.local_count)
                } else {
                    format!("{}.#local{}", self.ns, self.local_count)
                };
                self.local_ns = Some(ns.clone());
                ns
            }
        };
        let mut decl = self.class_named(c, false, name)?;
        let name = decl.name.clone();
        let qualified = format!("{ns}.{}", name.name);
        decl.name.name = qualified.clone();
        let (uses, assigns) = free_names(c);
        decl.captures = self
            .class_captures
            .get(&c.span.start)
            .cloned()
            .unwrap_or_default();
        self.hoisted.push(Item::Class(decl));
        Some(StmtKind::LocalClass {
            name,
            qualified,
            uses,
            assigns,
        })
    }

    pub(super) fn class_named(
        &mut self,
        c: &o::Class<'_>,
        exported: bool,
        name: Option<Ident>,
    ) -> Option<ClassDecl> {
        if let Some(d) = c.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return None;
        }
        let type_params = self.type_params(c.type_parameters.as_deref())?;
        let name = match (name, &c.id) {
            (Some(n), _) => n,
            (None, Some(id)) => self.ident(id.name.as_str(), id.span),
            (None, None) => {
                self.not_implemented("anonymous classes", c.span);
                return None;
            }
        };
        let extends = match &c.heritage {
            None => None,
            Some(h) => {
                let args = self.type_args(h.type_arguments.as_deref())?;
                match &h.expression {
                    o::Expression::Identifier(b) => {
                        Some((self.ident(b.name.as_str(), b.span), args))
                    }
                    other => {
                        self.not_implemented("this base class expression", other.span());
                        return None;
                    }
                }
            }
        };
        let mut implements = Vec::new();
        for i in &c.implements {
            match &i.expression {
                o::TSTypeName::IdentifierReference(r) => {
                    let args = self.type_args(i.type_arguments.as_deref())?;
                    implements.push((self.ident(r.name.as_str(), r.span), args))
                }
                _ => {
                    self.not_implemented("this `implements` clause", i.span);
                    return None;
                }
            }
        }
        let mut cb = ClassMembers::default();
        let mut ok = true;
        let ambient = self.is_ambient(c.declare);
        let outer_ambient = std::mem::replace(&mut self.ambient_class, ambient);
        let outer_this = self.this_type.replace(self_type(&name, &type_params));
        for el in &c.body.body {
            match el {
                o::ClassElement::PropertyDefinition(p) => {
                    ok &= self.class_property(p, &mut cb);
                }
                o::ClassElement::MethodDefinition(m) => {
                    ok &= self.class_method(m, &mut cb);
                }
                o::ClassElement::StaticBlock(b) => {
                    let mut stmts = Vec::new();
                    for s in &b.body {
                        self.stmt_into(s, &mut stmts);
                    }
                    let block = Block {
                        stmts: stmts.into(),
                        span: self.span(b.span),
                    };
                    cb.static_blocks.push((cb.fields.len(), block));
                }
                // `accessor x = v` behaves like a plain field.
                o::ClassElement::AccessorProperty(a) => {
                    ok &= self.class_accessor_property(a, &mut cb);
                }
                o::ClassElement::TSIndexSignature(s) => {
                    self.not_implemented("index signatures", s.span);
                    ok = false;
                }
            }
        }
        self.ambient_class = outer_ambient;
        self.this_type = outer_this;
        if ambient {
            self.ambient_members(&name.name, &mut cb);
        }
        for sig in cb.ctor_overloads {
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    "the constructor overload signature has no implementation",
                )
                .with_span(sig.span)
                .with_help("write the constructor with a body right after its overload signatures"),
            );
            ok = false;
        }
        for (mname, _, sig) in cb.method_overloads {
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!("the overload signature of `{mname}` has no implementation"),
                )
                .with_span(sig.span)
                .with_help("write the method with a body right after its overload signatures"),
            );
            ok = false;
        }
        if !ok {
            return None;
        }
        Some(ClassDecl {
            name,
            type_params,
            extends,
            implements,
            is_abstract: c.r#abstract,
            fields: cb.fields,
            methods: cb.methods,
            ctor: cb.ctor,
            static_blocks: cb.static_blocks,
            exported,
            captures: Vec::new(),
            span: self.span(c.span),
        })
    }

    /// Gives the constructor and methods of an ambient class, declared by
    /// signatures only, throwing bodies (overloaded ones an implementation
    /// `(...args: unknown[]): never`).
    fn ambient_members(&mut self, class: &str, cb: &mut ClassMembers) {
        let ctor_sigs = std::mem::take(&mut cb.ctor_overloads);
        if let (None, Some(first)) = (&cb.ctor, ctor_sigs.first()) {
            let span = first.span;
            let body = self.ambient_body(&format!("new {class}"), span);
            let (params, overloads) = if ctor_sigs.len() == 1 {
                (
                    ctor_sigs.into_iter().next().expect("one").params,
                    Vec::new(),
                )
            } else {
                (Self::ambient_overload_impl(span).0, ctor_sigs)
            };
            cb.ctor = Some(CtorDecl {
                params: params
                    .into_iter()
                    .map(|param| CtorParam {
                        param,
                        property: None,
                    })
                    .collect(),
                overloads,
                body,
                access: Access::Public,
                span,
            });
        }
        let mut groups: Vec<(String, bool, Vec<OverloadSig>)> = Vec::new();
        for (name, is_static, sig) in std::mem::take(&mut cb.method_overloads) {
            match groups.iter_mut().find(|g| g.0 == name && g.1 == is_static) {
                Some(g) => g.2.push(sig),
                None => groups.push((name, is_static, vec![sig])),
            }
        }
        for (name, is_static, mut sigs) in groups {
            let span = sigs[0].span;
            let shown = name.replace('#', " ");
            let body = self.ambient_body(&format!("{class}.{shown}"), span);
            let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                let s = sigs.pop().expect("one signature");
                (s.type_params, s.params, s.ret, Vec::new())
            } else {
                let (params, ret) = Self::ambient_overload_impl(span);
                (Vec::new(), params, ret, sigs)
            };
            cb.methods.push(MethodDecl {
                name: Ident { name, span },
                type_params,
                params,
                ret: Some(ret),
                overloads,
                body: Some(body),
                is_static,
                access: Access::Public,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
        }
    }

    /// Lowers a property definition of a class body into `cb`.
    /// Returns false after reporting an error.
    fn class_property(&mut self, p: &o::PropertyDefinition<'_>, cb: &mut ClassMembers) -> bool {
        if let Some(d) = p.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return false;
        }
        if p.r#type == o::PropertyDefinitionType::TSAbstractPropertyDefinition {
            let Some(name) = self.property_key(&p.key) else {
                return false;
            };
            let ty = p
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            let span = self.span(p.span);
            let acc = access(p.accessibility);
            // Desugar `abstract [readonly] x: T` into abstract
            // `get#x(): T` (and `set#x(v: T): void` if mutable).
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: getter(&name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: None,
                is_static: p.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            if !p.readonly {
                cb.methods.push(MethodDecl {
                    name: Ident {
                        name: setter(&name.name),
                        span: name.span,
                    },
                    type_params: Vec::new(),
                    params: vec![Param {
                        name: Ident {
                            name: "#v".into(),
                            span: name.span,
                        },
                        ty,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span,
                    }],
                    ret: Some(TypeExpr::Named(Ident {
                        name: "void".into(),
                        span,
                    })),
                    overloads: Vec::new(),
                    body: None,
                    is_static: p.r#static,
                    access: acc,
                    generator: false,
                    is_async: false,
                    span,
                    decorators: Vec::new(),
                });
            }
            return true;
        }
        if p.declare && p.value.is_some() {
            self.not_implemented("declared fields with an initializer", p.span);
            return false;
        }
        // `#private;` in a declaration file only says the class has private
        // fields (tsc emits it): nothing to declare.
        if self.ambient_class
            && p.type_annotation.is_none()
            && matches!(&p.key, o::PropertyKey::PrivateIdentifier(id) if id.name == "private")
        {
            return true;
        }
        let definite = p.definite || p.declare || self.ambient_class;
        let Some(name) = self.property_key(&p.key) else {
            return false;
        };
        let ty = p
            .type_annotation
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        // A static field of a declared class: a static getter (and setter)
        // that the host provides (it throws otherwise), as a static field
        // would need a value when the class is initialized.
        if self.ambient_class && p.r#static && p.value.is_none() {
            let span = self.span(p.span);
            let acc = access(p.accessibility);
            let getter = getter(&name.name);
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: getter.clone(),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: Some(self.ambient_body(&name.name, span)),
                is_static: true,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            if !p.readonly {
                cb.methods.push(MethodDecl {
                    name: Ident {
                        name: setter(&name.name),
                        span: name.span,
                    },
                    type_params: Vec::new(),
                    params: vec![Param {
                        name: Ident {
                            name: "#v".into(),
                            span: name.span,
                        },
                        ty,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span,
                    }],
                    ret: Some(TypeExpr::Named(Ident {
                        name: "void".into(),
                        span,
                    })),
                    overloads: Vec::new(),
                    body: Some(self.ambient_body(&name.name, span)),
                    is_static: true,
                    access: acc,
                    generator: false,
                    is_async: false,
                    span,
                    decorators: Vec::new(),
                });
            }
            return true;
        }
        let init = match &p.value {
            Some(v) => match self.expr(v) {
                Some(e) => Some(e),
                None => {
                    return false;
                }
            },
            None => None,
        };
        cb.fields.push(FieldDecl {
            name,
            ty,
            init,
            is_static: p.r#static,
            readonly: p.readonly,
            optional: p.optional,
            definite,
            access: access(p.accessibility),
            span: self.span(p.span),
        });
        true
    }

    /// Lowers a method, accessor or constructor definition of a class body into
    /// `cb`. Returns false after reporting an error.
    fn class_method(&mut self, m: &o::MethodDefinition<'_>, cb: &mut ClassMembers) -> bool {
        let mut ok = true;
        // Decorators of plain methods are kept for the checker
        // (the prelude's `@operator`); others are not supported.
        if let Some(d) = m.decorators.first() {
            if m.kind != o::MethodDefinitionKind::Method {
                self.unsupported(
                    codes::DECORATOR,
                    "decorators are not supported",
                    "call a wrapper function explicitly instead",
                    d.span,
                );
                return false;
            }
        }
        let mut decorators = Vec::new();
        for d in &m.decorators {
            match self.expr(&d.expression) {
                Some(e) => decorators.push(e),
                None => ok = false,
            }
        }
        let f = &m.value;
        match m.kind {
            o::MethodDefinitionKind::Constructor => {
                let Some(params) = self.params_with_properties(&f.params, true) else {
                    return false;
                };
                let Some(body) = &f.body else {
                    if let Some(p) = params.iter().find(|p| p.param.default.is_some()) {
                        self.not_implemented(
                            "default parameters in overload signatures",
                            p.param.span.into_oxc(),
                        );
                        return false;
                    }
                    let plain_params: Vec<Param> = params.into_iter().map(|p| p.param).collect();
                    let span = self.span(m.span);
                    cb.ctor_overloads.push(OverloadSig {
                        type_params: Vec::new(),
                        params: plain_params,
                        ret: TypeExpr::Named(Ident {
                            name: "void".into(),
                            span,
                        }),
                        span,
                    });
                    return ok;
                };
                let overloads = std::mem::take(&mut cb.ctor_overloads);
                let body = self.function_body(body);
                cb.ctor = Some(CtorDecl {
                    params,
                    overloads,
                    body,
                    access: access(m.accessibility),
                    span: self.span(m.span),
                });
            }
            kind => {
                let Some(mut name) = self.property_key(&m.key) else {
                    return false;
                };
                // Accessors are methods named `get#x` / `set#x`.
                match kind {
                    o::MethodDefinitionKind::Get => name.name = getter(&name.name),
                    o::MethodDefinitionKind::Set => name.name = setter(&name.name),
                    _ => {}
                }
                let Some(params) = self.params(&f.params) else {
                    return false;
                };
                let ret = f
                    .return_type
                    .as_ref()
                    .and_then(|t| self.type_expr(&t.type_annotation));
                let Some(ret) = self.resumable_ret(ret, f.generator, f.r#async, m.span) else {
                    return false;
                };
                let Some(type_params) = self.type_params(f.type_parameters.as_deref()) else {
                    return false;
                };
                let is_abstract = m.r#type == o::MethodDefinitionType::TSAbstractMethodDefinition;
                if f.body.is_none() && !is_abstract {
                    // Method overload signature (or, in an ambient class,
                    // any member signature: see `ambient_members`).
                    let ambient = self.ambient_class;
                    let ret = match ret {
                        None if ambient && kind == o::MethodDefinitionKind::Set => {
                            Some(TypeExpr::Named(Ident {
                                name: "void".into(),
                                span: self.span(m.span),
                            }))
                        }
                        ret => ret,
                    };
                    if !ambient
                        && (kind != o::MethodDefinitionKind::Method || f.r#async || f.generator)
                    {
                        self.not_implemented(
                            "accessor, `async` or generator overload signatures",
                            m.span,
                        );
                        return false;
                    }
                    if let Some(p) = params.iter().find(|p| p.default.is_some()) {
                        self.not_implemented(
                            "default parameters in overload signatures",
                            p.span.into_oxc(),
                        );
                        return false;
                    }
                    let Some(ret) = ret else {
                        self.unsupported(
                            codes::IMPLICIT_ANY,
                            "an overload signature needs a return type",
                            "write the return type, e.g. `: void`",
                            m.span,
                        );
                        return false;
                    };
                    cb.method_overloads.push((
                        name.name,
                        m.r#static,
                        OverloadSig {
                            type_params,
                            params,
                            ret,
                            span: self.span(m.span),
                        },
                    ));
                    return ok;
                }
                let overloads: Vec<OverloadSig> = {
                    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut cb.method_overloads)
                        .into_iter()
                        .partition(|(n, st, _)| *n == name.name && *st == m.r#static);
                    cb.method_overloads = rest;
                    mine.into_iter().map(|(_, _, s)| s).collect()
                };
                if !overloads.is_empty() && f.generator {
                    self.not_implemented("overloads of generator methods", m.span);
                    return false;
                }
                let body = match (&f.body, is_abstract) {
                    (Some(b), false) => Some(self.function_body(b)),
                    (None, true) => None,
                    _ => {
                        self.not_implemented("abstract method with body", m.span);
                        return false;
                    }
                };
                cb.methods.push(MethodDecl {
                    name,
                    type_params,
                    params,
                    ret,
                    overloads,
                    body,
                    is_static: m.r#static,
                    access: access(m.accessibility),
                    generator: f.generator,
                    is_async: f.r#async,
                    decorators,
                    span: self.span(m.span),
                });
            }
        }
        ok
    }

    /// Lowers an `accessor` property of a class body into `cb` (as a plain
    /// field). Returns false after reporting an error.
    fn class_accessor_property(
        &mut self,
        a: &o::AccessorProperty<'_>,
        cb: &mut ClassMembers,
    ) -> bool {
        if let Some(d) = a.decorators.first() {
            self.unsupported(
                codes::DECORATOR,
                "decorators are not supported",
                "call a wrapper function explicitly instead",
                d.span,
            );
            return false;
        }
        if a.r#type == o::AccessorPropertyType::TSAbstractAccessorProperty {
            let Some(name) = self.property_key(&a.key) else {
                return false;
            };
            let ty = a
                .type_annotation
                .as_ref()
                .and_then(|t| self.type_expr(&t.type_annotation));
            let span = self.span(a.span);
            let acc = access(a.accessibility);
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: getter(&name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: Vec::new(),
                ret: ty.clone(),
                overloads: Vec::new(),
                body: None,
                is_static: a.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            cb.methods.push(MethodDecl {
                name: Ident {
                    name: setter(&name.name),
                    span: name.span,
                },
                type_params: Vec::new(),
                params: vec![Param {
                    name: Ident {
                        name: "#v".into(),
                        span: name.span,
                    },
                    ty,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: Some(TypeExpr::Named(Ident {
                    name: "void".into(),
                    span,
                })),
                overloads: Vec::new(),
                body: None,
                is_static: a.r#static,
                access: acc,
                generator: false,
                is_async: false,
                span,
                decorators: Vec::new(),
            });
            return true;
        }
        let Some(name) = self.property_key(&a.key) else {
            return false;
        };
        let ty = a
            .type_annotation
            .as_ref()
            .and_then(|t| self.type_expr(&t.type_annotation));
        let init = match &a.value {
            Some(v) => match self.expr(v) {
                Some(e) => Some(e),
                None => {
                    return false;
                }
            },
            None => None,
        };
        cb.fields.push(FieldDecl {
            name,
            ty,
            init,
            is_static: a.r#static,
            readonly: false,
            optional: false,
            definite: a.definite,
            access: access(a.accessibility),
            span: self.span(a.span),
        });
        true
    }

    /// Lowers a class expression (hoisted as a local class).
    pub(super) fn lower_class_expr(&mut self, c: &o::Class<'_>) -> Option<ExprKind> {
        self.local_count += 1;
        let synth_name = match &c.id {
            Some(id) => self.ident(id.name.as_str(), id.span),
            None => self.ident(&format!("#class{}", self.local_count), c.span),
        };
        let StmtKind::LocalClass {
            qualified,
            uses,
            assigns,
            ..
        } = self.local_class(c, Some(synth_name))?
        else {
            unreachable!()
        };
        Some(ExprKind::ClassExpr {
            qualified,
            uses,
            assigns,
        })
    }
}
