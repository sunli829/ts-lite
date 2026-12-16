//! Accessors and methods as values (M7.5).
//!
//! `get x()` / `set x(v)` are methods named `get#x` / `set#x`. Reading
//! `o.x` calls the getter; assigning calls the setter, with the receiver
//! and the new value held in temporaries (compound assignment and `++`
//! read through the getter first). Reading a method without calling it
//! creates a closure capturing the receiver.

use std::collections::HashMap;

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty};
use tsl_syntax::ast;

use crate::{
    class::MethodInfo,
    destructure::{e, ident, member, name_expr},
    expr::error_expr,
    Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// A write through an accessor.
#[derive(Clone, Copy)]
pub(crate) enum Write<'e> {
    /// `o.x = v` or `o.x op= v`.
    Assign(Option<ast::BinaryOp>, &'e ast::Expr),
    /// `o.x++` and friends.
    Update { increment: bool, prefix: bool },
}

pub(crate) fn getter(name: &str) -> String {
    format!("get#{name}")
}

pub(crate) fn setter(name: &str) -> String {
    format!("set#{name}")
}

/// Bound-method adapters, by class and method name.
pub(crate) type BoundMethods = HashMap<(usize, String), FuncId>;

impl Checker<'_> {
    /// Whether `class` reads `name` through an accessor (it has a getter or
    /// a setter and no field of that name).
    pub(crate) fn has_accessor(&self, class: usize, name: &str) -> bool {
        let c = &self.classes[class];
        c.field(name).is_none()
            && (c.method(&getter(name)).is_some() || c.method(&setter(name)).is_some())
    }

    /// `o.x` through a getter.
    pub(crate) fn getter_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let name = getter(&property.name);
        if self.classes[class].method(&name).is_none() {
            self.error(
                codes::NO_PROPERTY,
                format!("property `{}` has a setter but no getter", property.name),
                property.span,
            );
            return error_expr(span);
        }
        let id = ident(&name, property.span);
        self.instance_call(ctx, obj, class, &id, &[], span)
    }

    /// A new constant temporary holding `value`, declared in the current
    /// scope; returns a reference to it.
    pub(crate) fn bind_temp(
        &mut self,
        ctx: &mut FnCtx,
        value: hir::Expr,
        out: &mut Vec<hir::Stmt>,
    ) -> ast::Expr {
        self.temps += 1;
        let name = format!("#tmp{}", self.temps);
        let span = value.span;
        let local = ctx.add_local(&name, value.ty);
        ctx.scopes.last_mut().expect("scope").insert(
            name.clone(),
            Binding::Local {
                id: local,
                mutable: false,
            },
        );
        out.push(hir::Stmt::Let { local, init: value });
        name_expr(&name, span)
    }

    /// Assignments (and `++` / `--`) to a property that is an accessor;
    /// `None` when `target` is something else.
    pub(crate) fn accessor_write(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        write: Write,
        span: Span,
    ) -> Option<hir::Expr> {
        let ast::ExprKind::Member {
            object,
            property,
            optional: false,
        } = &target.kind
        else {
            return None;
        };
        if !self.accessor_names.contains(&property.name) {
            return None;
        }
        let mut stmts = Vec::new();
        // `C.x = v`: a static accessor.
        if let ast::ExprKind::Ident(id) = &object.kind {
            if let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) {
                let statics = &self.classes[c].statics;
                if statics.contains_key(&property.name)
                    || !(statics.contains_key(&getter(&property.name))
                        || statics.contains_key(&setter(&property.name)))
                {
                    return None;
                }
                let setter_param = match statics.get(&setter(&property.name)) {
                    Some(crate::class::StaticMember::Method { func, .. }) => self.funcs
                        [func.0 as usize]
                        .params
                        .first()
                        .copied()
                        .or(Some(Ty::Error)),
                    _ => None,
                };
                let recv = (**object).clone();
                return Some(self.write_accessor(
                    ctx,
                    recv,
                    property,
                    setter_param,
                    write,
                    stmts,
                    span,
                ));
            }
        }
        // An instance accessor: the receiver's type is needed first. Paths
        // (`a.b.c`) are typed without evaluating them; anything else goes to
        // a temporary.
        let ty = match self.path_of(ctx, object) {
            Some((_, t)) => t,
            // `this` (kept as is: a constructor assigns its readonly
            // fields through it).
            None if matches!(object.kind, ast::ExprKind::This) => {
                self.check_expr(ctx, object, None).ty
            }
            None => {
                let obj = self.check_expr(ctx, object, None);
                if obj.ty == Ty::Error {
                    if let Write::Assign(_, v) = write {
                        self.check_expr(ctx, v, None);
                    }
                    return Some(error_expr(span));
                }
                let tmp = self.bind_temp(ctx, obj, &mut stmts);
                let target = e(
                    ast::ExprKind::Member {
                        object: Box::new(tmp),
                        property: property.clone(),
                        optional: false,
                    },
                    target.span,
                );
                let value = match self.accessor_write(ctx, &target, write, span) {
                    Some(v) => v,
                    None => match write {
                        Write::Assign(op, v) => self.assign(ctx, op, &target, v, span),
                        Write::Update { increment, prefix } => {
                            self.update(ctx, &target, increment, prefix, span)
                        }
                    },
                };
                let ty = value.ty;
                return Some(mk(
                    ExprKind::Seq {
                        stmts,
                        value: Box::new(value),
                    },
                    ty,
                    span,
                ));
            }
        };
        // `length` of a string (read-only) or an array (shortens it).
        if property.name == "length" && crate::proto::is_builtin_impl(ty) {
            let set_param = (ty != Ty::Str && !ty.is_readonly_array()).then_some(Ty::F64);
            let obj = self.check_expr(ctx, object, None);
            let recv = self.bind_temp(ctx, obj, &mut stmts);
            return Some(self.write_accessor(ctx, recv, property, set_param, write, stmts, span));
        }
        if let Some(members) = self.members_of(ty) {
            let gname = getter(&property.name);
            let sname = setter(&property.name);
            let has_get = members.methods.iter().any(|m| m.0 == gname);
            let set_param = members
                .methods
                .iter()
                .find(|m| m.0 == sname)
                .map(|m| m.1.first().copied().unwrap_or(Ty::Error));
            if has_get || set_param.is_some() {
                let obj = self.check_expr(ctx, object, None);
                let recv = self.bind_temp(ctx, obj, &mut stmts);
                return Some(
                    self.write_accessor(ctx, recv, property, set_param, write, stmts, span),
                );
            }
            return None;
        }
        let class = self.class_index(ty)?;
        if !self.has_accessor(class, &property.name) {
            return None;
        }
        let set_param = self.classes[class]
            .method(&setter(&property.name))
            .map(|m| {
                self.funcs[m.func.0 as usize]
                    .params
                    .first()
                    .copied()
                    .unwrap_or(Ty::Error)
            });
        let obj = self.check_expr(ctx, object, None);
        let recv = self.bind_temp(ctx, obj, &mut stmts);
        Some(self.write_accessor(ctx, recv, property, set_param, write, stmts, span))
    }

    /// Calls the setter of `recv.property` (`recv` may be evaluated more
    /// than once) with the new value; the result is the value assigned, or
    /// for postfix `++` / `--` the old value.
    #[allow(clippy::too_many_arguments)]
    fn write_accessor(
        &mut self,
        ctx: &mut FnCtx,
        recv: ast::Expr,
        property: &ast::Ident,
        set_param: Option<Ty>,
        write: Write,
        mut stmts: Vec<hir::Stmt>,
        span: Span,
    ) -> hir::Expr {
        let Some(param) = set_param else {
            self.readonly(property);
            if let Write::Assign(_, v) = write {
                self.check_expr(ctx, v, None);
            }
            return error_expr(span);
        };
        let read = member(&recv, &property.name, property.span);
        let binary = |op, lhs: ast::Expr, rhs: ast::Expr| {
            e(
                ast::ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                },
                span,
            )
        };
        let (new, old) = match write {
            Write::Assign(None, v) => (v.clone(), None),
            Write::Assign(Some(op), v) => (binary(op, read, v.clone()), None),
            Write::Update { increment, prefix } => {
                let current = self.check_expr(ctx, &read, None);
                let ty = current.ty;
                let old = self.bind_temp(ctx, current, &mut stmts);
                let Some(new) = self.step_expr(&old, ty, increment, span) else {
                    return error_expr(span);
                };
                (new, (!prefix).then_some(old))
            }
        };
        let value = self.check_expr_coerce(ctx, &new, param);
        let value = self.bind_temp(ctx, value, &mut stmts);
        let builtin = property.name == "length"
            && self
                .path_of(ctx, &recv)
                .is_some_and(|(_, t)| crate::proto::is_builtin_impl(t));
        let call = if builtin {
            let target = self.check_expr(ctx, &recv, None);
            let v = self.check_expr(ctx, &value, None);
            mk(
                ExprKind::Intrinsic {
                    op: hir::Intrinsic::SetLength,
                    args: vec![target, v],
                },
                Ty::Void,
                span,
            )
        } else {
            let call = e(
                ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(member(&recv, &setter(&property.name), property.span)),
                    type_args: Vec::new(),
                    args: vec![value.clone()],
                },
                span,
            );
            self.check_expr(ctx, &call, None)
        };
        stmts.push(hir::Stmt::Expr(call));
        let result = self.check_expr(ctx, &old.unwrap_or(value), None);
        let ty = result.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(result),
            },
            ty,
            span,
        )
    }

    /// `o.method` without a call: a closure capturing `o` that calls the
    /// method (through the vtable when it may be overridden).
    pub(crate) fn bound_method(
        &mut self,
        obj: hir::Expr,
        class: usize,
        m: &MethodInfo,
        span: Span,
    ) -> hir::Expr {
        let ret = self.method_ret(m.func, span);
        let params = self.funcs[m.func.0 as usize].params.clone();
        let fty = Ty::func(params.clone(), ret);
        let key = (class, m.name.clone());
        let w = match self.bound_methods.get(&key) {
            Some(&w) => w,
            None => {
                let w = self.bound_adapter(class, m, &params, ret, fty, span);
                self.bound_methods.insert(key, w);
                w
            }
        };
        mk(
            ExprKind::Closure {
                func: w,
                captures: vec![obj],
            },
            fty,
            span,
        )
    }

    pub(crate) fn bound_adapter(
        &mut self,
        class: usize,
        m: &MethodInfo,
        params: &[Ty],
        ret: Ty,
        fty: Ty,
        span: Span,
    ) -> FuncId {
        let recv_ty = self.classes[class].ty;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: fty,
            boxed: false,
        }];
        let mut args = vec![mk(ExprKind::Load(Place::Capture(0)), recv_ty, span)];
        for (i, &ty) in params.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty,
                boxed: false,
            });
            args.push(mk(
                ExprKind::Load(Place::Local(LocalId(i as u32 + 1))),
                ty,
                span,
            ));
        }
        let kind = if self.is_virtual(class, m.slot) {
            ExprKind::CallVirtual { slot: m.slot, args }
        } else {
            ExprKind::Call {
                func: self.direct_func(class, m.slot, m.func),
                args,
            }
        };
        let call = mk(kind, ret, span);
        let body = if ret == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            vec![hir::Stmt::Return(Some(call))]
        };
        let name = format!("<bound {}.{}>", self.classes[class].name, m.name);
        let w = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: name.clone(),
            source: FuncSource::Abstract,
            params: params.to_vec(),
            ret: Some(ret),
            state: CheckState::Done,
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: recv_ty,
                    boxed: false,
                }]),
            }),
            exported: false,
            this_class: None,
            class_scope: None,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        w
    }
}
