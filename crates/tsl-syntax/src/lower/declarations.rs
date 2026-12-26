//! Ambient declarations, and signatures waiting for their function.

use std::collections::{HashMap, HashSet};

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Diagnostic, Span};

use super::{types::collect_iface_sigs, Lowerer};
use crate::ast::*;

/// The name of the function a statement declares without a body (an
/// overload or ambient signature), if it does.
pub(super) fn bodiless_fn_name<'s>(stmt: &'s o::Statement<'_>) -> Option<&'s str> {
    let f = match stmt {
        o::Statement::FunctionDeclaration(f) => f,
        o::Statement::ExportDeclaration(e) => match &e.declaration {
            o::Declaration::FunctionDeclaration(f) => f,
            _ => return None,
        },
        _ => return None,
    };
    match f.body {
        None => f.id.as_ref().map(|i| i.name.as_str()),
        Some(_) => None,
    }
}

impl Lowerer {
    /// Whether a declaration (with the `declare` modifier or not) is ambient:
    /// it has no implementation in the program, the host provides it.
    pub(super) fn is_ambient(&self, declare: bool) -> bool {
        declare || self.ambient_file || self.declare_depth > 0
    }

    /// A declared class and an interface of the same name (`declare class
    /// C {}` with `interface C extends Base {}`): the interface's members,
    /// with those of its bases declared in this file, become members of
    /// the class (fields, and methods not provided by the host), as
    /// TypeScript merges the declarations; the interface is hidden.
    pub(super) fn merge_class_interfaces(&mut self, items: &mut [Item]) {
        let ifaces: HashMap<String, usize> = items
            .iter()
            .enumerate()
            .filter_map(|(k, it)| match it {
                Item::Interface(i) => Some((i.name.name.clone(), k)),
                _ => None,
            })
            .collect();
        let classes: Vec<(usize, usize)> = items
            .iter()
            .enumerate()
            .filter_map(|(k, it)| match it {
                Item::Class(c) => ifaces.get(&c.name.name).map(|&i| (k, i)),
                _ => None,
            })
            .collect();
        for (ck, ik) in classes {
            let mut sigs = Vec::new();
            let mut seen = HashSet::new();
            collect_iface_sigs(items, &ifaces, ik, &mut seen, &mut sigs);
            let Item::Class(c) = &mut items[ck] else {
                unreachable!()
            };
            let has = |c: &ClassDecl, n: &str| {
                c.fields.iter().any(|f| f.name.name == n && !f.is_static)
                    || c.methods.iter().any(|m| m.name.name == n && !m.is_static)
            };
            let mut methods: Vec<(Ident, Vec<OverloadSig>)> = Vec::new();
            for sig in sigs {
                match sig {
                    MemberSig::Property {
                        name,
                        ty,
                        readonly,
                        optional,
                    } if name.name != CALL_MEMBER && !has(c, &name.name) => {
                        let span = name.span;
                        c.fields.push(FieldDecl {
                            name,
                            ty: Some(ty),
                            init: None,
                            is_static: false,
                            readonly,
                            optional,
                            definite: true,
                            access: Access::Public,
                            span,
                        });
                    }
                    MemberSig::Method {
                        name,
                        type_params,
                        params,
                        ret,
                    } if !has(c, &name.name) => {
                        let span = name.span;
                        let sig = OverloadSig {
                            type_params,
                            params,
                            ret,
                            span,
                        };
                        match methods.iter_mut().find(|m| m.0.name == name.name) {
                            Some(m) => m.1.push(sig),
                            None => methods.push((name, vec![sig])),
                        }
                    }
                    _ => {}
                }
            }
            for (name, mut sigs) in methods {
                let span = name.span;
                let body = Some(self.ambient_body(&name.name, span));
                let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                    let s = sigs.pop().expect("one signature");
                    (s.type_params, s.params, Some(s.ret), Vec::new())
                } else {
                    let (params, ret) = Self::ambient_overload_impl(span);
                    (Vec::new(), params, Some(ret), sigs)
                };
                c.methods.push(MethodDecl {
                    name,
                    type_params,
                    params,
                    ret,
                    overloads,
                    body,
                    is_static: false,
                    access: Access::Public,
                    generator: false,
                    is_async: false,
                    decorators: Vec::new(),
                    span,
                });
            }
            if let Item::Interface(i) = &mut items[ik] {
                i.name.name = format!("#merged#{}", i.name.name.replace('.', "#"));
                i.extends.clear();
                i.members.clear();
            }
        }
    }

    /// The parameters and return type of the implementation of ambient
    /// overloads: `(...args: unknown[]): never`.
    pub(super) fn ambient_overload_impl(span: Span) -> (Vec<Param>, TypeExpr) {
        let named = |n: &str| {
            TypeExpr::Named(Ident {
                name: n.into(),
                span,
            })
        };
        let args = Param {
            name: Ident {
                name: "args".into(),
                span,
            },
            ty: Some(TypeExpr::Array(Box::new(named("unknown")), span)),
            optional: false,
            default: None,
            rest: true,
            pattern: None,
            span,
        };
        (vec![args], named("never"))
    }

    /// Emits the ambient functions whose signatures were collected (all of
    /// them, or all but the group named `keep`, which continues), each with
    /// a throwing body, named in the current namespace.
    pub(super) fn flush_ambient_fns(&mut self, keep: Option<&str>, items: &mut Vec<Item>) {
        let pending = std::mem::take(&mut self.ambient_fns);
        let (kept, done): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|(n, _, _)| Some(n.name.as_str()) == keep);
        self.ambient_fns = kept;
        let mut groups: Vec<(Ident, bool, Vec<OverloadSig>)> = Vec::new();
        for (name, exported, sig) in done {
            let exported = exported || self.declare_depth > 0;
            match groups.iter_mut().find(|g| g.0.name == name.name) {
                Some(g) => g.2.push(sig),
                None => groups.push((name, exported, vec![sig])),
            }
        }
        for (mut name, exported, mut sigs) in groups {
            let span = sigs[0].span;
            let body = self.ambient_body(&name.name, span);
            if !self.ns.is_empty() {
                name.name = format!("{}.{}", self.ns, name.name);
                if exported {
                    self.ns_exports.push(name.name.clone());
                }
            }
            let (type_params, params, ret, overloads) = if sigs.len() == 1 {
                let s = sigs.pop().expect("one signature");
                (s.type_params, s.params, s.ret, Vec::new())
            } else {
                let (params, ret) = Self::ambient_overload_impl(span);
                (Vec::new(), params, ret, sigs)
            };
            items.push(Item::Function(FnDecl {
                name,
                type_params,
                params,
                ret: Some(ret),
                overloads,
                body,
                exported,
                generator: false,
                is_async: false,
                rest_unrollable: false,
                native: None,
                proto: None,
                span,
            }));
        }
    }

    /// Reports overload signatures without an implementation.
    pub(super) fn unimplemented_overloads(&mut self) {
        for (name, sig) in std::mem::take(&mut self.overloads) {
            self.diags.push(
                Diagnostic::error(
                    codes::NOT_IMPLEMENTED,
                    format!("the overload signature of `{name}` has no implementation"),
                )
                .with_span(sig.span)
                .with_help("write the function with a body right after its overload signatures"),
            );
        }
    }

    /// The functions declared in a declaration file.
    pub fn declarations(&mut self, program: &o::Program<'_>) -> Vec<Declared> {
        let mut out = Vec::new();
        for stmt in &program.body {
            match stmt {
                o::Statement::FunctionDeclaration(f) => self.declared_fn(f, None, &mut out),
                o::Statement::ClassDeclaration(c) => self.declared_class(c, None, &mut out),
                o::Statement::TSExternalModuleDeclaration(m) => {
                    let Some(name) = m.id.value.as_str() else {
                        self.not_implemented("module names with lone surrogates", m.id.span);
                        continue;
                    };
                    let Some(body) = &m.body else { continue };
                    for s in &body.body {
                        match s {
                            o::Statement::FunctionDeclaration(f) => {
                                self.declared_fn(f, Some(name), &mut out)
                            }
                            o::Statement::ClassDeclaration(c) => {
                                self.declared_class(c, Some(name), &mut out)
                            }
                            o::Statement::ExportDeclaration(e) => match &e.declaration {
                                o::Declaration::FunctionDeclaration(f) => {
                                    self.declared_fn(f, Some(name), &mut out)
                                }
                                o::Declaration::ClassDeclaration(c) => {
                                    self.declared_class(c, Some(name), &mut out)
                                }
                                other => self.not_implemented(
                                    "a declaration other than a function",
                                    other.span(),
                                ),
                            },
                            other => self.not_implemented(
                                "a declaration other than a function",
                                other.span(),
                            ),
                        }
                    }
                }
                other => self.not_implemented("a declaration other than a function", other.span()),
            }
        }
        out
    }

    fn declared_fn(&mut self, f: &o::Function<'_>, module: Option<&str>, out: &mut Vec<Declared>) {
        let Some(id) = &f.id else { return };
        let name = self.ident(&id.name, id.span);
        if let Some(d) = self.declared_sig(f, name, module) {
            out.push(Declared::Fn(d));
        }
    }

    fn declared_class(&mut self, c: &o::Class<'_>, module: Option<&str>, out: &mut Vec<Declared>) {
        let Some(id) = &c.id else { return };
        if c.type_parameters.is_some() || c.heritage.is_some() {
            self.not_implemented("generic or derived host classes", c.span);
            return;
        }
        let mut ctor = None;
        let mut methods = Vec::new();
        for element in &c.body.body {
            let o::ClassElement::MethodDefinition(m) = element else {
                self.not_implemented("class members other than methods", element.span());
                continue;
            };
            if m.r#static {
                self.not_implemented("static members of host classes", m.span);
                continue;
            }
            match m.kind {
                o::MethodDefinitionKind::Constructor => ctor = self.params(&m.value.params),
                o::MethodDefinitionKind::Method => {
                    let Some(key) = m
                        .key
                        .static_name()
                        .and_then(|k| k.as_str().map(str::to_string))
                    else {
                        self.not_implemented("computed method names", m.span);
                        continue;
                    };
                    let name = self.ident(&key, m.key.span());
                    if let Some(d) = self.declared_sig(&m.value, name, None) {
                        methods.push(d);
                    }
                }
                _ => self.not_implemented("getters and setters", m.span),
            }
        }
        out.push(Declared::Class(DeclaredClass {
            module: module.map(str::to_string),
            name: self.ident(&id.name, id.span),
            ctor,
            methods,
            span: self.span(c.span),
        }));
    }

    fn declared_sig(
        &mut self,
        f: &o::Function<'_>,
        name: Ident,
        module: Option<&str>,
    ) -> Option<DeclaredFn> {
        if f.type_parameters.is_some() {
            self.not_implemented("generic host functions", f.span);
            return None;
        }
        let params = self.params(&f.params)?;
        let Some(ret) = f.return_type.as_ref() else {
            self.diags.push(
                Diagnostic::error(
                    codes::NEEDS_RETURN_TYPE,
                    "a declared function needs a return type",
                )
                .with_span(self.span(f.span)),
            );
            return None;
        };
        let ret = self.type_expr(&ret.type_annotation)?;
        Some(DeclaredFn {
            module: module.map(str::to_string),
            name,
            params,
            ret,
            span: self.span(f.span),
        })
    }

    /// An ambient `const name: <T>(...) => R` (`declare const Plot: <T =
    /// any>(props: PlotProps<T>) => JSX.Element`): the name and its generic
    /// function type, declared as the ambient function `name<T>(...): R`.
    pub(super) fn ambient_generic_fn_type<'b>(
        &self,
        d: &'b o::VariableDeclaration<'b>,
    ) -> Option<(&'b o::BindingIdentifier<'b>, &'b o::TSFunctionType<'b>)> {
        let [decl] = d.declarations.as_slice() else {
            return None;
        };
        if d.kind != o::VariableDeclarationKind::Const
            || decl.init.is_some()
            || !self.is_ambient(d.declare)
        {
            return None;
        }
        let o::BindingPattern::BindingIdentifier(id) = &decl.id else {
            return None;
        };
        let mut t = &decl.type_annotation.as_ref()?.type_annotation;
        while let o::TSType::TSParenthesizedType(p) = t {
            t = &p.type_annotation;
        }
        match t {
            o::TSType::TSFunctionType(f)
                if f.type_parameters.is_some() && f.this_param.is_none() =>
            {
                Some((id, f))
            }
            _ => None,
        }
    }
}
