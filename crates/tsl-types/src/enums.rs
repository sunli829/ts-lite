//! Enums (M7.6).
//!
//! Every member is a compile-time constant: `E.A` is replaced by its value,
//! and the enum type is `number` (numeric enums) or `string` (string
//! enums). There is no enum object at run time.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, Binding, Checker};

pub(crate) struct EnumInfo {
    pub name: String,
    pub ty: Ty,
    pub members: Vec<(String, Const)>,
}

/// ECMAScript `ToInt32`.
fn to_i32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    x.trunc().rem_euclid(4294967296.0) as u32 as i32
}

impl Checker<'_> {
    pub(crate) fn declare_enum(&mut self, d: &ast::EnumDecl) {
        let mut members: Vec<(String, Const)> = Vec::new();
        let mut next = Some(0.0);
        for (name, init) in &d.members {
            if members.iter().any(|m| m.0 == name.name) {
                self.error(
                    codes::DUPLICATE,
                    format!("enum member `{}` is declared more than once", name.name),
                    name.span,
                );
                continue;
            }
            let value = match init {
                None => match next {
                    Some(n) => Const::F64(n),
                    None => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("enum member `{}` needs an initializer", name.name),
                            name.span,
                        );
                        continue;
                    }
                },
                Some(e) => match self.enum_const(&d.name.name, &members, e) {
                    Some(c) => c,
                    None => {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            "an enum member must be initialized with a constant expression",
                            e.span,
                        );
                        continue;
                    }
                },
            };
            next = match value {
                Const::F64(n) => Some(n + 1.0),
                _ => None,
            };
            members.push((name.name.clone(), value));
        }
        let numeric = members.iter().all(|m| matches!(m.1, Const::F64(_)));
        let textual = members.iter().all(|m| matches!(m.1, Const::Str(_)));
        let ty = if numeric {
            Ty::F64
        } else if textual {
            Ty::Str
        } else {
            self.error(
                codes::NOT_IMPLEMENTED,
                "enums mixing numbers and strings are not supported",
                d.name.span,
            );
            Ty::Error
        };
        let idx = self.enums.len();
        self.enums.push(EnumInfo {
            name: d.name.name.clone(),
            ty,
            members,
        });
        self.declare_module_name(&d.name, Binding::Enum(idx));
    }

    /// Evaluates a constant enum initializer.
    fn enum_const(&self, this: &str, members: &[(String, Const)], e: &ast::Expr) -> Option<Const> {
        let num = |e: &ast::Expr| match self.enum_const(this, members, e)? {
            Const::F64(n) => Some(n),
            _ => None,
        };
        Some(match &e.kind {
            ast::ExprKind::Number { value, .. } => Const::F64(*value),
            ast::ExprKind::Str(s) => Const::Str(s.clone()),
            ast::ExprKind::Template { quasis, exprs } if exprs.is_empty() => {
                Const::Str(quasis.concat())
            }
            ast::ExprKind::Ident(id) => members.iter().find(|m| m.0 == id.name)?.1.clone(),
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let ast::ExprKind::Ident(en) = &object.kind else {
                    return None;
                };
                let list = if en.name == this {
                    members
                } else {
                    match self.module_scope.get(&en.name) {
                        Some(Binding::Enum(i)) => &self.enums[*i].members[..],
                        _ => return None,
                    }
                };
                list.iter().find(|m| m.0 == property.name)?.1.clone()
            }
            ast::ExprKind::Unary { op, expr } => {
                let n = num(expr)?;
                Const::F64(match op {
                    ast::UnaryOp::Neg => -n,
                    ast::UnaryOp::Plus => n,
                    ast::UnaryOp::BitNot => !to_i32(n) as f64,
                    _ => return None,
                })
            }
            ast::ExprKind::Binary { op, lhs, rhs } => {
                if *op == ast::BinaryOp::Add {
                    let l = self.enum_const(this, members, lhs)?;
                    let r = self.enum_const(this, members, rhs)?;
                    return Some(match (l, r) {
                        (Const::F64(a), Const::F64(b)) => Const::F64(a + b),
                        (Const::Str(a), Const::Str(b)) => Const::Str(a + &b),
                        _ => return None,
                    });
                }
                let (a, b) = (num(lhs)?, num(rhs)?);
                let shift = (to_i32(b) & 31) as u32;
                Const::F64(match op {
                    ast::BinaryOp::Sub => a - b,
                    ast::BinaryOp::Mul => a * b,
                    ast::BinaryOp::Div => a / b,
                    ast::BinaryOp::Rem => a % b,
                    ast::BinaryOp::Exp => a.powf(b),
                    ast::BinaryOp::Shl => to_i32(a).wrapping_shl(shift) as f64,
                    ast::BinaryOp::Shr => (to_i32(a) >> shift) as f64,
                    ast::BinaryOp::UShr => ((to_i32(a) as u32) >> shift) as f64,
                    ast::BinaryOp::BitAnd => (to_i32(a) & to_i32(b)) as f64,
                    ast::BinaryOp::BitOr => (to_i32(a) | to_i32(b)) as f64,
                    ast::BinaryOp::BitXor => (to_i32(a) ^ to_i32(b)) as f64,
                    _ => return None,
                })
            }
            _ => return None,
        })
    }

    /// `E.A`: the member's value.
    pub(crate) fn enum_member(
        &mut self,
        idx: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let info = &self.enums[idx];
        match info.members.iter().find(|m| m.0 == property.name) {
            Some((_, c)) => hir::Expr {
                kind: ExprKind::Const(c.clone()),
                ty: info.ty,
                span,
            },
            None => {
                let msg = format!("enum `{}` has no member `{}`", info.name, property.name);
                self.error(codes::NO_PROPERTY, msg, property.span);
                error_expr(span)
            }
        }
    }
}
