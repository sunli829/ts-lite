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

use tsl_diagnostics::Span;
use tsl_hir::{self as hir, ExprKind, GlobalId, Place, Ty};
use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx, GlobalInfo};

/// A variable captured by a local class.
#[derive(Debug, Clone)]
pub(crate) struct ClassCapture {
    pub name: String,
    pub field: u32,
    pub global: GlobalId,
    /// Present for reassigned (`boxed`) outer variables: `field` holds a
    /// getter closure `() => x`, and `set_field` holds `(v: T) => { x = v; }`,
    /// sharing the enclosing function's heap cell.
    pub set_field: Option<u32>,
    pub set_global: Option<GlobalId>,
    pub elem_ty: Ty,
}

pub(crate) fn capture_field(name: &str) -> String {
    format!("{name}#cap")
}

pub(crate) fn capture_set_field(name: &str) -> String {
    format!("{name}#capset")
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
            let stored_ty = if boxed {
                Ty::func(Vec::new(), ty)
            } else {
                ty
            };
            let existing = self
                .class_captures
                .get(&class)
                .and_then(|cs| cs.iter().find(|c| &c.name == name))
                .cloned();
            let global = match &existing {
                Some(c) => {
                    self.globals[c.global.0 as usize].ty = Some(stored_ty);
                    c.global
                }
                None => {
                    self.globals.push(GlobalInfo {
                        name: format!("{}.{field}", self.classes[class].name),
                        ty: Some(stored_ty),
                        span: decl.name.span,
                        maybe_unset: false,
                    });
                    GlobalId(self.globals.len() as u32 - 1)
                }
            };
            self.classes[class].fields[fi].ty = stored_ty;
            self.classes[class].fields[fi].init = Some(hir::Expr {
                kind: ExprKind::Load(Place::Global(global)),
                ty: stored_ty,
                span: decl.name.span,
            });
            let (set_field, set_global) = if boxed {
                let sname = capture_set_field(name);
                let set_ty = Ty::func(vec![ty], Ty::Void);
                let sg = match existing.as_ref().and_then(|c| c.set_global) {
                    Some(g) => {
                        self.globals[g.0 as usize].ty = Some(set_ty);
                        g
                    }
                    None => {
                        self.globals.push(GlobalInfo {
                            name: format!("{}.{sname}", self.classes[class].name),
                            ty: Some(set_ty),
                            span: decl.name.span,
                            maybe_unset: false,
                        });
                        GlobalId(self.globals.len() as u32 - 1)
                    }
                };
                let sfi = match self.classes[class].field(&sname) {
                    Some((i, _)) => i,
                    None => {
                        let i = self.classes[class].fields.len();
                        self.classes[class].fields.push(crate::class::FieldInfo {
                            name: sname,
                            ty: set_ty,
                            readonly: true,
                            access: ast::Access::Private,
                            owner: class,
                            span: decl.name.span,
                            init: None,
                            param: None,
                        });
                        i
                    }
                };
                self.classes[class].fields[sfi].ty = set_ty;
                self.classes[class].fields[sfi].init = Some(hir::Expr {
                    kind: ExprKind::Load(Place::Global(sg)),
                    ty: set_ty,
                    span: decl.name.span,
                });
                (Some(sfi as u32), Some(sg))
            } else {
                (None, None)
            };
            bound.push(ClassCapture {
                name: name.clone(),
                field: fi as u32,
                global,
                set_field,
                set_global,
                elem_ty: ty,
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
    /// a captured variable (calling the getter closure for mutable captures).
    pub(crate) fn captured_by_class(
        &self,
        ctx: &FnCtx,
        name: &str,
        span: Span,
    ) -> Option<ast::Expr> {
        let class = ctx.this_class?;
        let field = capture_field(name);
        let (fi, f) = self.classes[class].field(&field)?;
        let cap = self
            .class_captures
            .get(&f.owner)?
            .iter()
            .find(|c| c.field as usize == fi)?;
        let member = ast::Expr {
            kind: ast::ExprKind::Member {
                object: Box::new(ast::Expr {
                    kind: ast::ExprKind::This,
                    span,
                }),
                property: ast::Ident { name: field, span },
                optional: false,
            },
            span,
        };
        if cap.set_field.is_some() {
            Some(ast::Expr {
                kind: ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(member),
                    type_args: Vec::new(),
                    args: Vec::new(),
                },
                span,
            })
        } else {
            Some(member)
        }
    }

    /// If `name` is a mutably captured variable of the enclosing local class,
    /// returns `(get_field_name, set_field_name, elem_ty)`.
    pub(crate) fn captured_by_class_mut(
        &self,
        ctx: &FnCtx,
        name: &str,
    ) -> Option<(String, String, Ty)> {
        let class = ctx.this_class?;
        let field = capture_field(name);
        let (fi, f) = self.classes[class].field(&field)?;
        let cap = self
            .class_captures
            .get(&f.owner)?
            .iter()
            .find(|c| c.field as usize == fi)?;
        cap.set_field?;
        Some((field, capture_set_field(name), cap.elem_ty))
    }

    /// Builds statements staging all variables captured by `class` (and its
    /// ancestors) into their staging globals.
    pub(crate) fn stage_class_captures_stmts(
        &mut self,
        ctx: &mut FnCtx,
        class: usize,
        span: Span,
    ) -> Vec<hir::Stmt> {
        let mut stmts = Vec::new();
        let mut c = Some(class);
        while let Some(k) = c {
            for cap in self.class_captures.get(&k).cloned().unwrap_or_default() {
                if let Some(sg) = cap.set_global {
                    // Boxed/reassigned variable: stage `() => x` and `(v: T) => { x = v; }`.
                    let get_ty = self.globals[cap.global.0 as usize]
                        .ty
                        .unwrap_or(Ty::Error);
                    let set_ty = self.globals[sg.0 as usize].ty.unwrap_or(Ty::Error);
                    let get_lam = ast::Expr {
                        kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
                            name: None,
                            params: Vec::new(),
                            ret: Some(ast::TypeExpr::Internal(cap.elem_ty.to_raw(), span)),
                            body: ast::LambdaBody::Expr(Box::new(ast::Expr {
                                kind: ast::ExprKind::Ident(ast::Ident {
                                    name: cap.name.clone(),
                                    span,
                                }),
                                span,
                            })),
                            is_arrow: true,
                            is_async: false,
                            is_generator: false,
                            span,
                        })),
                        span,
                    };
                    let gv = self.check_expr_coerce(ctx, &get_lam, get_ty);
                    stmts.push(hir::Stmt::Expr(hir::Expr {
                        kind: ExprKind::Assign {
                            place: Place::Global(cap.global),
                            value: Box::new(gv),
                        },
                        ty: get_ty,
                        span,
                    }));
                    let set_lam = ast::Expr {
                        kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
                            name: None,
                            params: vec![ast::Param {
                                name: ast::Ident {
                                    name: "#v".into(),
                                    span,
                                },
                                ty: Some(ast::TypeExpr::Internal(cap.elem_ty.to_raw(), span)),
                                optional: false,
                                default: None,
                                rest: false,
                                pattern: None,
                                span,
                            }],
                            ret: Some(ast::TypeExpr::Named(ast::Ident {
                                name: "void".into(),
                                span,
                            })),
                            body: ast::LambdaBody::Block(ast::Block {
                                stmts: vec![ast::Stmt {
                                    kind: ast::StmtKind::Expr(ast::Expr {
                                        kind: ast::ExprKind::Assign {
                                            op: None,
                                            target: Box::new(ast::Expr {
                                                kind: ast::ExprKind::Ident(ast::Ident {
                                                    name: cap.name.clone(),
                                                    span,
                                                }),
                                                span,
                                            }),
                                            value: Box::new(ast::Expr {
                                                kind: ast::ExprKind::Ident(ast::Ident {
                                                    name: "#v".into(),
                                                    span,
                                                }),
                                                span,
                                            }),
                                        },
                                        span,
                                    }),
                                    span,
                                }],
                                span,
                            }),
                            is_arrow: true,
                            is_async: false,
                            is_generator: false,
                            span,
                        })),
                        span,
                    };
                    let sv = self.check_expr_coerce(ctx, &set_lam, set_ty);
                    stmts.push(hir::Stmt::Expr(hir::Expr {
                        kind: ExprKind::Assign {
                            place: Place::Global(sg),
                            value: Box::new(sv),
                        },
                        ty: set_ty,
                        span,
                    }));
                } else {
                    let id = ast::Expr {
                        kind: ast::ExprKind::Ident(ast::Ident {
                            name: cap.name.clone(),
                            span,
                        }),
                        span,
                    };
                    let ty = self.globals[cap.global.0 as usize]
                        .ty
                        .unwrap_or(Ty::Error);
                    let value = self.check_expr_coerce(ctx, &id, ty);
                    stmts.push(hir::Stmt::Expr(hir::Expr {
                        kind: ExprKind::Assign {
                            place: Place::Global(cap.global),
                            value: Box::new(value),
                        },
                        ty,
                        span,
                    }));
                }
            }
            c = self.classes[k].parent;
        }
        stmts
    }

    /// `new C(...)`: stores the variables captured by `C` and its base
    /// classes in their staging globals first.
    pub(crate) fn stage_captures(&mut self, ctx: &mut FnCtx, new: hir::Expr) -> hir::Expr {
        let ExprKind::New { class, .. } = &new.kind else {
            return new;
        };
        let stmts = self.stage_class_captures_stmts(ctx, class.0 as usize, new.span);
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
