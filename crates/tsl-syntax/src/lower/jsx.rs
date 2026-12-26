//! JSX elements, left for a transform to compile (see [`crate::jsx`]).

use oxc_ast::ast as o;
use tsl_diagnostics::codes;

use super::Lowerer;
use crate::ast::*;

impl Lowerer {
    /// The type of JSX elements: `JSX.Element` of the JSX import source's
    /// `jsx-runtime` module (tsconfig `jsxImportSource`), else the global
    /// `JSX` namespace's.
    fn jsx_element_type(&mut self, span: oxc_span::Span) -> TypeExpr {
        let name = match self.jsx_import_source.clone() {
            Some(source) => {
                let alias = self.import_alias(&format!("{source}/jsx-runtime"), span);
                format!("{alias}.JSX.Element")
            }
            None => "JSX.Element".to_string(),
        };
        TypeExpr::Named(self.ident(&name, span))
    }

    /// `<C a={x} {...p}>children</C>` as written (see `crate::jsx` for
    /// what it becomes).
    pub(super) fn jsx_element(&mut self, el: &o::JSXElement<'_>) -> Option<Expr> {
        let span = self.span(el.span);
        let open = &el.opening_element;
        let type_args = match &open.type_arguments {
            Some(ta) => ta
                .params
                .iter()
                .map(|t| self.type_expr(t))
                .collect::<Option<Vec<_>>>()?,
            None => Vec::new(),
        };
        let name = self.jsx_tag(&open.name)?;
        let mut attrs = Vec::new();
        for attr in &open.attributes {
            match attr {
                o::JSXAttributeItem::Attribute(a) => {
                    let name = match &a.name {
                        o::JSXAttributeName::Identifier(i) => self.ident(&i.name, i.span),
                        o::JSXAttributeName::NamespacedName(n) => {
                            self.ident(&format!("{}:{}", n.namespace.name, n.name.name), n.span)
                        }
                    };
                    let value = match &a.value {
                        // `<C disabled />`
                        None => None,
                        Some(o::JSXAttributeValue::StringLiteral(s)) => Some(Expr {
                            kind: ExprKind::Str(s.value.as_str().unwrap_or_default().to_string()),
                            span: self.span(s.span),
                        }),
                        Some(o::JSXAttributeValue::ExpressionContainer(c)) => match &c.expression {
                            o::JSXExpression::EmptyExpression(e) => {
                                self.unsupported(
                                    codes::SYNTAX,
                                    "a JSX attribute value cannot be empty",
                                    "write an expression between the braces",
                                    e.span,
                                );
                                return None;
                            }
                            other => Some(self.expr(other.as_expression()?)?),
                        },
                        Some(o::JSXAttributeValue::Element(e)) => Some(self.jsx_element(e)?),
                        Some(o::JSXAttributeValue::Fragment(f)) => Some(self.jsx_fragment(f)?),
                    };
                    attrs.push(JsxAttr::Named {
                        name,
                        value,
                        span: self.span(a.span),
                    });
                }
                o::JSXAttributeItem::SpreadAttribute(s) => {
                    attrs.push(JsxAttr::Spread(self.expr(&s.argument)?));
                }
            }
        }
        let children = self.jsx_child_list(&el.children)?;
        let elem_ty = self.jsx_element_type(el.span);
        Some(Expr {
            kind: ExprKind::JsxElement(Box::new(JsxElement {
                name: Some(name),
                type_args,
                attrs,
                children,
                elem_ty,
                span,
            })),
            span,
        })
    }

    /// `<>children</>` as written.
    pub(super) fn jsx_fragment(&mut self, f: &o::JSXFragment<'_>) -> Option<Expr> {
        let span = self.span(f.span);
        let children = self.jsx_child_list(&f.children)?;
        let elem_ty = self.jsx_element_type(f.span);
        Some(Expr {
            kind: ExprKind::JsxElement(Box::new(JsxElement {
                name: None,
                type_args: Vec::new(),
                attrs: Vec::new(),
                children,
                elem_ty,
                span,
            })),
            span,
        })
    }

    /// The children of an element or fragment (empty `{}` left out).
    fn jsx_child_list(&mut self, children: &[o::JSXChild<'_>]) -> Option<Vec<JsxChild>> {
        let mut items = Vec::new();
        for c in children {
            match c {
                o::JSXChild::Text(t) => items.push(JsxChild::Text {
                    raw: t.value.to_string(),
                    span: self.span(t.span),
                }),
                o::JSXChild::Element(e) => items.push(JsxChild::Expr(self.jsx_element(e)?)),
                o::JSXChild::Fragment(f) => items.push(JsxChild::Expr(self.jsx_fragment(f)?)),
                o::JSXChild::ExpressionContainer(c) => match &c.expression {
                    o::JSXExpression::EmptyExpression(_) => {}
                    other => items.push(JsxChild::Expr(self.expr(other.as_expression()?)?)),
                },
                o::JSXChild::Spread(s) => items.push(JsxChild::Spread(self.expr(&s.expression)?)),
            }
        }
        Some(items)
    }

    /// The tag of a JSX element: `C`, `div`, `ns.C`, `this.C`, `this`,
    /// `svg:rect`.
    fn jsx_tag(&mut self, name: &o::JSXElementName<'_>) -> Option<JsxName> {
        Some(match name {
            o::JSXElementName::IdentifierReference(i) => {
                JsxName::Ident(self.ident(&i.name, i.span))
            }
            o::JSXElementName::Identifier(i) => JsxName::Ident(self.ident(&i.name, i.span)),
            o::JSXElementName::MemberExpression(m) => {
                JsxName::Member(Box::new(self.jsx_member(m)?))
            }
            o::JSXElementName::ThisExpression(t) => JsxName::This(self.span(t.span)),
            o::JSXElementName::NamespacedName(n) => JsxName::Namespaced(
                self.ident(&format!("{}:{}", n.namespace.name, n.name.name), n.span),
            ),
        })
    }

    fn jsx_member(&mut self, m: &o::JSXMemberExpression<'_>) -> Option<Expr> {
        let object = match &m.object {
            o::JSXMemberExpressionObject::IdentifierReference(i) => Expr {
                kind: ExprKind::Ident(self.ident(&i.name, i.span)),
                span: self.span(i.span),
            },
            o::JSXMemberExpressionObject::MemberExpression(inner) => self.jsx_member(inner)?,
            o::JSXMemberExpressionObject::ThisExpression(t) => Expr {
                kind: ExprKind::This,
                span: self.span(t.span),
            },
        };
        Some(Expr {
            kind: ExprKind::Member {
                object: Box::new(object),
                property: self.ident(&m.property.name, m.property.span),
                optional: false,
            },
            span: self.span(m.span),
        })
    }
}
