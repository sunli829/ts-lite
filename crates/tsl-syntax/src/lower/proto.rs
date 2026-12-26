//! Methods assigned to a prototype (`X.prototype.m = f`).

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{codes, Diagnostic};

use super::{function::rest_unrollable, names::well_known_symbol, Lowerer};
use crate::ast::*;

/// `X.prototype.m = function (this: T, ...) { ... }` with identifiers `X`
/// and `m` (the checker accepts it only in the prelude; other prototype
/// assignments are rejected as modifying a prototype).
pub(super) fn proto_assignment<'e, 'a>(
    e: &'e o::Expression<'a>,
) -> Option<(&'e str, &'e str, &'e o::Function<'a>)> {
    let o::Expression::AssignmentExpression(a) = e.without_parentheses() else {
        return None;
    };
    if a.operator != o::AssignmentOperator::Assign {
        return None;
    }
    let (class, method) = proto_target(&a.left)?;
    let o::Expression::FunctionExpression(f) = a.right.without_parentheses() else {
        return None;
    };
    f.this_param.as_ref()?.type_annotation.as_ref()?;
    Some((class, method, f))
}

/// `X.prototype.m` or `X.prototype[Symbol.iterator]` (method `@@iterator`,
/// any well-known symbol) with identifier `X`: `X` and the method name.
fn proto_target<'e>(target: &'e o::AssignmentTarget<'_>) -> Option<(&'e str, &'e str)> {
    let (object, method, optional) = match target {
        o::AssignmentTarget::StaticMemberExpression(m) => {
            (&m.object, m.property.name.as_str(), m.optional)
        }
        o::AssignmentTarget::ComputedMemberExpression(m) => match &m.expression {
            o::Expression::StaticMemberExpression(k) => {
                (&m.object, well_known_symbol(k)?, m.optional)
            }
            _ => return None,
        },
        _ => return None,
    };
    let o::Expression::StaticMemberExpression(proto) = object else {
        return None;
    };
    let o::Expression::Identifier(class) = &proto.object else {
        return None;
    };
    if proto.property.name != "prototype" || optional || proto.optional {
        return None;
    }
    Some((class.name.as_str(), method))
}

/// `X.prototype.m = f` with identifiers `X`, `m` and `f`.
pub(super) fn proto_alias<'e>(e: &'e o::Expression<'_>) -> Option<(&'e str, &'e str, &'e str)> {
    let o::Expression::AssignmentExpression(a) = e.without_parentheses() else {
        return None;
    };
    if a.operator != o::AssignmentOperator::Assign {
        return None;
    }
    let (class, method) = proto_target(&a.left)?;
    let o::Expression::Identifier(f) = a.right.without_parentheses() else {
        return None;
    };
    Some((class, method, f.name.as_str()))
}

/// Whether `f` has a `this` parameter (lowered to `#this`).
pub(super) fn has_this(f: &FnDecl) -> bool {
    f.params.first().is_some_and(|p| p.name.name == "#this")
}

impl Lowerer {
    /// Marks the functions assigned to prototypes (`X.prototype.m = f;`) as
    /// methods (`FnDecl::proto`); functions with a `this` parameter must be.
    pub(super) fn link_proto_aliases(&mut self, items: &mut [Item]) {
        for (name, class, method, span) in std::mem::take(&mut self.proto_aliases) {
            let f = items.iter_mut().find_map(|it| match it {
                Item::Function(f) if f.name.name == name && has_this(f) && f.proto.is_none() => {
                    Some(f)
                }
                _ => None,
            });
            match f {
                Some(f) => {
                    f.name.name = format!("{class}#prototype#{method}");
                    f.proto = Some((class, method));
                }
                None => self.prototype(span),
            }
        }
        for it in items.iter() {
            if let Item::Function(f) = it {
                if has_this(f) && f.proto.is_none() {
                    self.diags.push(
                        Diagnostic::error(
                            codes::NOT_IMPLEMENTED,
                            "a function with a `this` parameter must be a prototype method"
                                .to_string(),
                        )
                        .with_span(f.name.span),
                    );
                }
            }
        }
    }

    /// The parameter `this: T` of `f`, as the parameter `#this` (see
    /// `FnDecl::proto`).
    pub(super) fn this_param(&mut self, f: &o::Function<'_>) -> Option<Option<Param>> {
        let Some(this) = &f.this_param else {
            return Some(None);
        };
        // `this: void`: the function does not use `this`.
        if this
            .type_annotation
            .as_ref()
            .is_some_and(|t| matches!(t.type_annotation, o::TSType::TSVoidKeyword(_)))
        {
            return Some(None);
        }
        let Some(ty) = &this.type_annotation else {
            self.unsupported(
                codes::IMPLICIT_ANY,
                "the `this` parameter needs a type",
                "write its type, e.g. `this: string`",
                this.span,
            );
            return None;
        };
        Some(Some(Param {
            name: self.ident("#this", this.span),
            ty: Some(self.type_expr(&ty.type_annotation)?),
            default: None,
            optional: false,
            rest: false,
            pattern: None,
            span: self.span(this.span),
        }))
    }

    /// `X.prototype.m = function (this: T, ...) { ... };`: a method of the
    /// built-in type `X` denotes (see `FnDecl::proto`).
    pub(super) fn proto_method(&mut self, e: &o::Expression<'_>) -> Option<FnDecl> {
        let (class, method, f) = proto_assignment(e)?;
        let Some(body) = &f.body else { return None };
        let type_params = self.type_params(f.type_parameters.as_deref())?;
        let mut params = vec![self.this_param(f)??];
        params.extend(self.params(&f.params)?);
        let ret = match &f.return_type {
            Some(t) => Some(self.type_expr(&t.type_annotation)?),
            None => None,
        };
        let rest_unrollable = params
            .last()
            .is_some_and(|p| p.rest && p.pattern.is_none() && rest_unrollable(&p.name.name, body));
        let body = self.body_with_this(body, true);
        Some(FnDecl {
            // Not a dotted name (that would be a namespace member).
            name: self.ident(&format!("{class}#prototype#{method}"), e.span()),
            type_params,
            params,
            ret,
            overloads: Vec::new(),
            body,
            exported: false,
            generator: f.generator,
            is_async: f.r#async,
            rest_unrollable,
            native: None,
            proto: Some((class.to_string(), method.to_string())),
            span: self.span(f.span),
        })
    }
}
