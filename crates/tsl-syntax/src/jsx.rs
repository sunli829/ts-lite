//! The default JSX transform: what JSX elements left by the embedder's
//! [`crate::SyntaxTransform`]s (all of them without one) become, by tsc's
//! rules for function components.
//!
//! `<C a={x} {...p}>children</C>` is a call of the component with its
//! props, `C({ a: x, ...p, children })` (one child is the `children` value,
//! several an array of them), and `<>children</>` the array of the
//! children; either is converted to the JSX element type
//! ([`ExprKind::Jsx`]).

use tsl_diagnostics::{codes, Diagnostic, Diagnostics, Span};

use crate::{
    ast::*,
    visit::{walk_expr, VisitMut},
};

/// Compiles the JSX elements of `m` (see the module documentation).
pub fn desugar(m: &mut Module) -> Diagnostics {
    let mut d = Desugar {
        diags: Diagnostics::new(),
    };
    d.visit_module(m);
    d.diags
}

struct Desugar {
    diags: Diagnostics,
}

impl Desugar {
    fn not_implemented(&mut self, what: &str, span: Span) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!("{what} is not implemented yet"),
            )
            .with_span(span),
        );
    }

    /// The expression for `el` (its children already compiled).
    fn element(&mut self, el: JsxElement) -> Option<ExprKind> {
        let span = el.span;
        let Some(name) = el.name else {
            let items = self.children(el.children)?;
            return Some(ExprKind::Jsx(
                Box::new(Expr {
                    kind: ExprKind::Array(items),
                    span,
                }),
                el.elem_ty,
            ));
        };
        if !el.type_args.is_empty() {
            self.not_implemented("type arguments of JSX elements", span);
            return None;
        }
        let callee = match name {
            // Lower-case tags are intrinsic elements (`JSX.IntrinsicElements`).
            JsxName::Ident(i) if is_intrinsic(&i.name) => {
                self.not_implemented("intrinsic JSX elements (lower-case tags)", i.span);
                return None;
            }
            JsxName::Ident(i) => Expr {
                span: i.span,
                kind: ExprKind::Ident(i),
            },
            JsxName::Member(e) => *e,
            JsxName::This(s) => Expr {
                kind: ExprKind::This,
                span: s,
            },
            JsxName::Namespaced(n) => {
                self.not_implemented("namespaced JSX tags", n.span);
                return None;
            }
        };
        let mut props: Vec<(Ident, Expr)> = Vec::new();
        for a in el.attrs {
            match a {
                JsxAttr::Named { name, value, span } => {
                    // `<C disabled />`
                    let value = value.unwrap_or(Expr {
                        kind: ExprKind::Bool(true),
                        span,
                    });
                    props.push((name, value));
                }
                // (Spreads as in object literals, `...` entries.)
                JsxAttr::Spread(v) => props.push((
                    Ident {
                        name: "...".into(),
                        span: v.span,
                    },
                    v,
                )),
            }
        }
        let mut items = self.children(el.children)?;
        let children = match items.len() {
            0 => None,
            1 => items.pop(),
            _ => Some(Expr {
                kind: ExprKind::Array(items),
                span,
            }),
        };
        if let Some(c) = children {
            props.push((
                Ident {
                    name: "children".into(),
                    span,
                },
                c,
            ));
        }
        let call = Expr {
            kind: ExprKind::Call {
                optional: false,
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: vec![Expr {
                    kind: ExprKind::Object(props),
                    span,
                }],
            },
            span,
        };
        Some(ExprKind::Jsx(Box::new(call), el.elem_ty))
    }

    /// The children of an element or fragment, with JSX text cleaned up as
    /// in tsc (lines trimmed, blank lines and empty texts dropped).
    fn children(&mut self, children: Vec<JsxChild>) -> Option<Vec<Expr>> {
        let mut items = Vec::new();
        for c in children {
            match c {
                JsxChild::Text { raw, span } => {
                    if let Some(text) = crate::jsx_text(&raw) {
                        items.push(Expr {
                            kind: ExprKind::Str(text),
                            span,
                        });
                    }
                }
                JsxChild::Expr(e) => items.push(e),
                JsxChild::Spread(e) => {
                    self.not_implemented("spread JSX children", e.span);
                    return None;
                }
            }
        }
        Some(items)
    }
}

/// Whether a JSX tag name is an intrinsic element's (lower-case, or with a
/// `-`), as in tsc.
pub fn is_intrinsic(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) || name.contains('-')
}

impl VisitMut for Desugar {
    fn visit_expr(&mut self, e: &mut Expr) {
        // The children first.
        walk_expr(self, e);
        if let ExprKind::JsxElement(_) = e.kind {
            let ExprKind::JsxElement(el) = std::mem::replace(&mut e.kind, ExprKind::Null) else {
                unreachable!()
            };
            if let Some(kind) = self.element(*el) {
                e.kind = kind;
            }
        }
    }
}
