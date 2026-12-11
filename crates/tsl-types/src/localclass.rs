//! Local classes using variables of their function (C5b).
//!
//! A class declared inside a function is a module item; the variables of
//! the function it refers to (`ClassDecl::captures`, found syntactically)
//! are hidden instance fields `name#cap`, the first fields the class
//! initializes. Each such field has a staging global: `new K(...)` stores
//! the variables' current values there, and the constructor copies them
//! into the object. Inside the class, a name that is not otherwise visible
//! reads the field of `this`.
//!
//! The values are copied, so a captured variable must not be reassigned
//! (checked: such variables are rejected).

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, GlobalId, Place, Ty};
use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx, GlobalInfo};

/// A variable captured by a local class.
#[derive(Debug, Clone)]
pub(crate) struct ClassCapture {
    pub name: String,
    pub field: u32,
    pub global: GlobalId,
}

pub(crate) fn capture_field(name: &str) -> String {
    format!("{name}#cap")
}

/// Names visible everywhere that are never captured.
fn is_global_name(name: &str) -> bool {
    matches!(
        name,
        "undefined"
            | "NaN"
            | "Infinity"
            | "Math"
            | "Number"
            | "String"
            | "Boolean"
            | "console"
            | "JSON"
            | "Object"
            | "Array"
            | "Promise"
            | "performance"
            | "globalThis"
            | "isNaN"
            | "isFinite"
            | "parseInt"
            | "parseFloat"
            | "i32"
            | "i64"
            | "u8"
            | "f32"
            | "f64"
    )
}

impl Checker<'_> {
    /// The hidden fields of class `idx` (see the module documentation):
    /// those of `captures` that are neither module names nor inherited.
    pub(crate) fn capture_fields(
        &self,
        captures: &[String],
        inherited: &[crate::class::FieldInfo],
    ) -> Vec<String> {
        captures
            .iter()
            .filter(|n| !is_global_name(n) && self.module_get(n).is_none())
            .map(|n| capture_field(n))
            .filter(|f| !inherited.iter().any(|g| &g.name == f))
            .collect()
    }

    /// At the declaration of local class `class` in a function: binds its
    /// hidden fields to the function's variables and checks its field
    /// initializers (which may use them).
    pub(crate) fn bind_class_captures(&mut self, ctx: &mut FnCtx, class: usize) {
        let decl = self.class_decl(class).clone();
        if decl.captures.is_empty() {
            return;
        }
        self.resolve_class(class);
        let mut bound = Vec::new();
        for name in &decl.captures {
            let field = capture_field(name);
            let Some((fi, f)) = self.classes[class].field(&field) else {
                continue;
            };
            if f.owner != class {
                continue;
            }
            let (ty, boxed) = match self.resolve_name(ctx, name) {
                Some(Binding::Local { id, .. }) => {
                    let l = &ctx.locals[id.0 as usize];
                    (l.ty, l.boxed)
                }
                Some(Binding::Captured(i)) => {
                    let c = &ctx.captures[i as usize];
                    (c.ty, c.boxed)
                }
                _ => continue,
            };
            if boxed {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "class `{}` uses variable `{name}`, which is reassigned; a class \
                         declared in a function can only use variables that are not \
                         reassigned",
                        decl.name.name.rsplit('.').next().unwrap_or_default()
                    ),
                    decl.name.span,
                );
                // Bound all the same (no errors at its uses).
            }
            let global = match self
                .class_captures
                .get(&class)
                .and_then(|cs| cs.iter().find(|c| &c.name == name))
            {
                Some(c) => {
                    self.globals[c.global.0 as usize].ty = Some(ty);
                    c.global
                }
                None => {
                    self.globals.push(GlobalInfo {
                        name: format!("{}.{field}", self.classes[class].name),
                        ty: Some(ty),
                        span: decl.name.span,
                        maybe_unset: false,
                    });
                    GlobalId(self.globals.len() as u32 - 1)
                }
            };
            self.classes[class].fields[fi].ty = ty;
            self.classes[class].fields[fi].init = Some(hir::Expr {
                kind: ExprKind::Load(Place::Global(global)),
                ty,
                span: decl.name.span,
            });
            bound.push(ClassCapture {
                name: name.clone(),
                field: fi as u32,
                global,
            });
        }
        self.class_captures.insert(class, bound);
        self.check_class_initializers(class);
        self.refresh_subclass_fields(class);
    }

    /// Copies the field types of `class` into its subclasses.
    fn refresh_subclass_fields(&mut self, class: usize) {
        let tys: Vec<Ty> = self.classes[class].fields.iter().map(|f| f.ty).collect();
        for j in 0..self.classes.len() {
            if j != class && self.is_subclass(j, class) {
                for (i, &t) in tys.iter().enumerate() {
                    self.classes[j].fields[i].ty = t;
                }
            }
        }
    }

    /// Whether the instance field initializers of `class` are checked when
    /// its declaration is reached (it captures variables).
    pub(crate) fn has_capture_fields(&self, class: usize) -> bool {
        let c = &self.classes[class];
        c.fields
            .iter()
            .any(|f| f.owner == class && f.name.ends_with("#cap"))
    }

    /// Inside a local class: `name` as the hidden field of `this` holding
    /// a captured variable.
    pub(crate) fn captured_by_class(
        &self,
        ctx: &FnCtx,
        name: &str,
        span: Span,
    ) -> Option<ast::Expr> {
        let class = ctx.this_class?;
        let field = capture_field(name);
        let (fi, f) = self.classes[class].field(&field)?;
        self.class_captures
            .get(&f.owner)?
            .iter()
            .any(|c| c.field as usize == fi)
            .then(|| ast::Expr {
                kind: ast::ExprKind::Member {
                    object: Box::new(ast::Expr {
                        kind: ast::ExprKind::This,
                        span,
                    }),
                    property: ast::Ident { name: field, span },
                    optional: false,
                },
                span,
            })
    }

    /// `new C(...)`: stores the variables captured by `C` and its base
    /// classes in their staging globals first.
    pub(crate) fn stage_captures(&mut self, ctx: &mut FnCtx, new: hir::Expr) -> hir::Expr {
        let ExprKind::New { class, .. } = &new.kind else {
            return new;
        };
        let mut stmts = Vec::new();
        let mut c = Some(class.0 as usize);
        while let Some(k) = c {
            for cap in self.class_captures.get(&k).cloned().unwrap_or_default() {
                let id = ast::Expr {
                    kind: ast::ExprKind::Ident(ast::Ident {
                        name: cap.name.clone(),
                        span: new.span,
                    }),
                    span: new.span,
                };
                let ty = self.globals[cap.global.0 as usize].ty.unwrap_or(Ty::Error);
                let value = self.check_expr_coerce(ctx, &id, ty);
                stmts.push(hir::Stmt::Expr(hir::Expr {
                    kind: ExprKind::Assign {
                        place: Place::Global(cap.global),
                        value: Box::new(value),
                    },
                    ty,
                    span: new.span,
                }));
            }
            c = self.classes[k].parent;
        }
        if stmts.is_empty() {
            return new;
        }
        let (ty, span) = (new.ty, new.span);
        hir::Expr {
            kind: ExprKind::Seq {
                stmts,
                value: Box::new(new),
            },
            ty,
            span,
        }
    }
}
