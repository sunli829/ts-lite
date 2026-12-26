//! Properties assigned to a function right after it is declared
//! (TypeScript's "expando" functions):
//!
//! ```ts
//! const read = (): T => value;
//! read.set = (v: T): void => { value = v; };
//! ```
//!
//! make `read` a function with properties, of type `{ (): T; set: (v: T)
//! => void }` as in tsc. ts-lite builds such a value as one object whose
//! function is the hidden member `#call` ([`CALL_MEMBER`]), so the
//! declaration becomes `const read = { #call: () => value, set: ... }` and
//! the assignments go. Only assignments directly after the declaration
//! are taken: of function expressions (moving a closure up does not change
//! what it sees then), and of other values not reading the function
//! (`read.key = key`: nothing runs between); other property writes on a
//! function stay errors.

use crate::{
    ast::*,
    visit::{walk_block, walk_expr, walk_lambda, walk_module, VisitMut},
};

/// The prefix of the name the functions of an expando refer to it by (the
/// checker binds it to the object being made, as `this` in an object
/// literal's methods).
pub const SELF_PREFIX: &str = "#self:";

/// Renames the references to `from` (not shadowed by a parameter) to `to`.
struct Rename<'a> {
    from: &'a str,
    to: &'a str,
}

impl VisitMut for Rename<'_> {
    fn visit_expr(&mut self, e: &mut Expr) {
        if let ExprKind::Ident(id) = &mut e.kind {
            if id.name == self.from {
                id.name = self.to.to_string();
            }
            return;
        }
        walk_expr(self, e);
    }
    fn visit_lambda(&mut self, l: &mut Lambda) {
        let shadowed = l.params.iter().any(|p| p.name.name == self.from);
        if !shadowed {
            walk_lambda(self, l);
        }
    }
}

/// Whether an expression reads `name`.
struct Refers<'a> {
    name: &'a str,
    found: bool,
}

impl VisitMut for Refers<'_> {
    fn visit_expr(&mut self, e: &mut Expr) {
        if let ExprKind::Ident(id) = &e.kind {
            self.found |= id.name == self.name;
            return;
        }
        walk_expr(self, e);
    }
}

/// Rewrites the expando functions of `m` (see the module documentation).
pub fn rewrite(m: &mut Module) {
    let items = std::mem::take(&mut m.items);
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        if let Item::Stmt(s) = &item {
            if let Some(Item::Stmt(decl)) = out.last_mut() {
                if absorb(decl, s) {
                    continue;
                }
            }
        }
        out.push(item);
    }
    m.items = out;
    walk_module(&mut Expando, m);
}

struct Expando;

impl VisitMut for Expando {
    fn visit_block(&mut self, b: &mut Block) {
        let stmts = std::mem::take(&mut b.stmts);
        let mut out: Vec<Stmt> = Vec::with_capacity(stmts.len());
        for s in stmts {
            if let Some(decl) = out.last_mut() {
                if absorb(decl, &s) {
                    continue;
                }
            }
            out.push(s);
        }
        b.stmts = out.into();
        walk_block(self, b);
    }
}

/// Whether `s` (`name.p = function`) was taken into `decl` (`const name =
/// function`, or one already made an object of `#call` and properties).
fn absorb(decl: &mut Stmt, s: &Stmt) -> bool {
    let StmtKind::Expr(Expr {
        kind:
            ExprKind::Assign {
                op: None,
                target,
                value,
            },
        ..
    }) = &s.kind
    else {
        return false;
    };
    let ExprKind::Member {
        object,
        property,
        optional: false,
    } = &target.kind
    else {
        return false;
    };
    let ExprKind::Ident(obj) = &object.kind else {
        return false;
    };
    if property.name == CALL_MEMBER {
        return false;
    }
    // (A value other than a function is evaluated where the declaration
    // is, as nothing runs between: only one not reading the function.)
    if !matches!(value.kind, ExprKind::Lambda(_)) {
        let mut refers = Refers {
            name: &obj.name,
            found: false,
        };
        refers.visit_expr(&mut (**value).clone());
        if refers.found {
            return false;
        }
    }
    let StmtKind::Let {
        kind: LetKind::Const,
        name,
        init: Some(init),
        ..
    } = &mut decl.kind
    else {
        return false;
    };
    if name.name != obj.name {
        return false;
    }
    let self_name = format!("{SELF_PREFIX}{}", name.name);
    let mut value = (**value).clone();
    Rename {
        from: &name.name,
        to: &self_name,
    }
    .visit_expr(&mut value);
    match &mut init.kind {
        ExprKind::Lambda(_) => {
            let span = init.span;
            let mut f = std::mem::replace(
                init,
                Expr {
                    kind: ExprKind::Null,
                    span,
                },
            );
            Rename {
                from: &name.name,
                to: &self_name,
            }
            .visit_expr(&mut f);
            *init = Expr {
                kind: ExprKind::Object(vec![
                    (
                        Ident {
                            name: CALL_MEMBER.into(),
                            span,
                        },
                        f,
                    ),
                    (property.clone(), value),
                ]),
                span,
            };
            true
        }
        ExprKind::Object(props)
            if props.first().is_some_and(|p| p.0.name == CALL_MEMBER)
                && !props.iter().any(|p| p.0.name == property.name) =>
        {
            props.push((property.clone(), value));
            true
        }
        _ => false,
    }
}
