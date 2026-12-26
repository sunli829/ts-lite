//! Destructuring patterns.

use oxc_ast::ast as o;
use oxc_span::GetSpan;

use super::Lowerer;
use crate::ast::*;

impl Lowerer {
    /// A binding pattern (declarations, parameters, `for...of`, `catch`).
    pub(super) fn binding_pattern(&mut self, p: &o::BindingPattern<'_>) -> Option<Pattern> {
        Some(match p {
            o::BindingPattern::BindingIdentifier(id) => {
                if id.name.as_str() == "arguments" {
                    self.arguments(id.span);
                }
                Pattern::Target(Expr {
                    kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                    span: self.span(id.span),
                })
            }
            o::BindingPattern::ArrayPattern(a) => {
                let mut elems = Vec::new();
                for e in &a.elements {
                    elems.push(match e.as_binding_pattern() {
                        Some(e) => Some(self.binding_elem(e)?),
                        None => None,
                    });
                }
                let rest = match &a.rest {
                    Some(r) => Some(Box::new(self.binding_pattern(&r.argument)?)),
                    None => None,
                };
                Pattern::Array {
                    elems,
                    rest,
                    span: self.span(a.span),
                }
            }
            o::BindingPattern::ObjectPattern(o) => {
                let mut props = Vec::new();
                for p in &o.properties {
                    let key = self.property_key(&p.key)?;
                    props.push((key, self.binding_elem(&p.value)?));
                }
                let rest = match &o.rest {
                    Some(r) => Some(Box::new(self.binding_pattern(&r.argument)?)),
                    None => None,
                };
                Pattern::Object {
                    props,
                    rest,
                    span: self.span(o.span),
                }
            }
            o::BindingPattern::AssignmentPattern(a) => {
                self.not_implemented("a default value here", a.span);
                return None;
            }
        })
    }

    fn binding_elem(&mut self, p: &o::BindingPattern<'_>) -> Option<PatElem> {
        match p {
            o::BindingPattern::AssignmentPattern(a) => Some(PatElem {
                pattern: self.binding_pattern(&a.left)?,
                default: Some(self.expr(&a.right)?),
            }),
            other => Some(PatElem {
                pattern: self.binding_pattern(other)?,
                default: None,
            }),
        }
    }

    /// An assignment target: an assignable expression or a pattern.
    pub(super) fn assign_target(&mut self, t: &o::AssignmentTarget<'_>) -> Option<Pattern> {
        Some(match t {
            o::AssignmentTarget::AssignmentTargetIdentifier(id) => Pattern::Target(Expr {
                kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                span: self.span(id.span),
            }),
            o::AssignmentTarget::StaticMemberExpression(m) => {
                Pattern::Target(self.member_target(m)?)
            }
            o::AssignmentTarget::PrivateFieldExpression(m) => {
                Pattern::Target(self.private_member(m)?)
            }
            o::AssignmentTarget::ComputedMemberExpression(m) => {
                Pattern::Target(self.computed_member(m)?)
            }
            o::AssignmentTarget::ArrayAssignmentTarget(a) => {
                let mut elems = Vec::new();
                for e in &a.elements {
                    elems.push(match e.as_assignment_target_maybe_default() {
                        Some(e) => Some(self.assign_elem(e)?),
                        None => None,
                    });
                }
                let rest = match &a.rest {
                    Some(r) => Some(Box::new(self.assign_target(&r.target)?)),
                    None => None,
                };
                Pattern::Array {
                    elems,
                    rest,
                    span: self.span(a.span),
                }
            }
            o::AssignmentTarget::ObjectAssignmentTarget(o) => {
                let mut props = Vec::new();
                for p in &o.properties {
                    match p {
                        o::AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i) => {
                            let key = self.ident(i.binding.name.as_str(), i.binding.span);
                            let default = match &i.init {
                                Some(e) => Some(self.expr(e)?),
                                None => None,
                            };
                            let target = Expr {
                                kind: ExprKind::Ident(key.clone()),
                                span: key.span,
                            };
                            props.push((
                                key,
                                PatElem {
                                    pattern: Pattern::Target(target),
                                    default,
                                },
                            ));
                        }
                        o::AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            let key = self.property_key(&p.name)?;
                            props.push((key, self.assign_elem(&p.binding)?));
                        }
                    }
                }
                let rest = match &o.rest {
                    Some(r) => Some(Box::new(self.assign_target(&r.target)?)),
                    None => None,
                };
                Pattern::Object {
                    props,
                    rest,
                    span: self.span(o.span),
                }
            }
            other => {
                self.not_implemented("this assignment target", other.span());
                return None;
            }
        })
    }

    fn assign_elem(&mut self, e: &o::AssignmentTargetMaybeDefault<'_>) -> Option<PatElem> {
        match e {
            o::AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => Some(PatElem {
                pattern: self.assign_target(&d.binding)?,
                default: Some(self.expr(&d.init)?),
            }),
            other => match other.as_assignment_target() {
                Some(t) => Some(PatElem {
                    pattern: self.assign_target(t)?,
                    default: None,
                }),
                None => {
                    self.not_implemented("this assignment target", other.span());
                    None
                }
            },
        }
    }

    /// `const { [k]: v, a, ...rest } = init` (computed keys, a dictionary
    /// as the source): `v` and `a` read from it and `rest` a copy without
    /// the keys, as plain declarations.
    pub(super) fn computed_key_pattern(
        &mut self,
        kind: LetKind,
        op: &o::ObjectPattern<'_>,
        init: &o::Expression<'_>,
        out: &mut Vec<Stmt>,
    ) {
        let span = self.span(op.span);
        let ex = |kind| Expr { kind, span };
        let name_of = |p: &o::BindingPattern<'_>| match p {
            o::BindingPattern::BindingIdentifier(id) => Some(id.name.to_string()),
            _ => None,
        };
        let Some(init) = self.expr(init) else {
            return;
        };
        let decl = |name: String, init: Expr| Stmt {
            kind: StmtKind::Let {
                kind,
                name: Ident { name, span },
                ty: None,
                init: Some(init),
            },
            span,
        };
        self.local_count += 1;
        let src = format!("#pick{}x{}", self.file.0, self.local_count);
        let mut stmts = vec![Stmt {
            kind: StmtKind::Let {
                kind: LetKind::Const,
                name: Ident {
                    name: src.clone(),
                    span,
                },
                ty: None,
                init: Some(init),
            },
            span,
        }];
        let src_ref = || Expr {
            kind: ExprKind::Ident(Ident {
                name: src.clone(),
                span,
            }),
            span,
        };
        let mut keys = Vec::new();
        for p in &op.properties {
            let Some(name) = name_of(&p.value) else {
                self.not_implemented("computed member names with this pattern", p.span);
                return;
            };
            let key = if self.static_property_key(&p.key).is_none() {
                {
                    let Some(k) = p.key.as_expression().and_then(|e| self.expr(e)) else {
                        return;
                    };
                    self.local_count += 1;
                    let kname = format!("#key{}x{}", self.file.0, self.local_count);
                    stmts.push(Stmt {
                        kind: StmtKind::Let {
                            kind: LetKind::Const,
                            name: Ident {
                                name: kname.clone(),
                                span,
                            },
                            ty: None,
                            init: Some(k),
                        },
                        span,
                    });
                    let key = ex(ExprKind::Ident(Ident { name: kname, span }));
                    keys.push(key.clone());
                    stmts.push(decl(
                        name,
                        ex(ExprKind::Index {
                            object: Box::new(src_ref()),
                            index: Box::new(key),
                            optional: false,
                        }),
                    ));
                    continue;
                }
            } else {
                let Some(k) = self.property_key(&p.key) else {
                    return;
                };
                k
            };
            keys.push(ex(ExprKind::Str(key.name.clone())));
            stmts.push(decl(
                name,
                ex(ExprKind::Member {
                    object: Box::new(src_ref()),
                    property: key,
                    optional: false,
                }),
            ));
        }
        if let Some(r) = &op.rest {
            let Some(rest) = name_of(&r.argument) else {
                self.not_implemented("this rest pattern", r.span);
                return;
            };
            // A copy, then the keys deleted.
            stmts.push(decl(
                rest.clone(),
                ex(ExprKind::Object(vec![(
                    Ident {
                        name: "...".into(),
                        span,
                    },
                    src_ref(),
                )])),
            ));
            for k in keys {
                stmts.push(Stmt {
                    kind: StmtKind::Expr(ex(ExprKind::Unary {
                        op: UnaryOp::Delete,
                        expr: Box::new(ex(ExprKind::Index {
                            object: Box::new(ex(ExprKind::Ident(Ident {
                                name: rest.clone(),
                                span,
                            }))),
                            index: Box::new(k),
                            optional: false,
                        })),
                    })),
                    span,
                });
            }
        }
        out.extend(stmts);
    }

    /// `const <pattern> = name;`
    pub(super) fn destructure_stmt(
        &mut self,
        kind: LetKind,
        pattern: Pattern,
        name: &Ident,
    ) -> Stmt {
        Stmt {
            kind: StmtKind::LetPattern {
                kind,
                pattern,
                ty: None,
                init: Expr {
                    kind: ExprKind::Ident(name.clone()),
                    span: name.span,
                },
            },
            span: name.span,
        }
    }
}
