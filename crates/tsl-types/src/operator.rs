//! Operator overloading, for the prelude and extension modules only.
//!
//! A method decorated with `@operator("+")` (the decorator is the
//! function `operator` of the module `native:operator`, bound to
//! `hir::Prim::Operator`) implements that operator for instances of its
//! class and of its subclasses:
//!
//! | operator | method | use |
//! |---|---|---|
//! | `"[]"` | `get(index): V` | `o[i]` |
//! | `"[]="` | `set(index, value): void` | `o[i] = v`, `o[i] op= v`, `o[i]++` |
//! | `"+"`, `"-"`, `"*"`, `"/"`, `"%"`, `"**"`, `"<<"`, `">>"`, `">>>"`, `"&"`, `"\|"`, `"^"` | `add(other): T` | `a + b`, `a += b` |
//! | `"=="` | `eq(other): boolean` | `a === b`, `a !== b` (also `==`, `!=`) |
//! | `"<=>"` | `cmp(other): i32` | `a < b` is `a.cmp(b) < 0` (also `<=`, `>`, `>=`) |
//! | `"-"` (no parameter), `"~"` | `neg(): T` | `-a`, `~a` |
//! | `"++"`, `"--"` | `inc(): T` | `a++`, `--a` (the result is assigned back) |
//!
//! The left operand selects the method; the right one must be assignable
//! to its parameter. The use sites are ordinary method calls (through the
//! vtable when a subclass overrides the method).

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, CmpOp, ExprKind, Place, Ty};
use tsl_syntax::ast;

use crate::{
    accessor::Write,
    class::MethodInfo,
    destructure::{e, ident, member, number},
    expr::error_expr,
    Binding, Checker, FnCtx, FuncSource,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// An operator a class implements.
#[derive(Debug, Clone)]
pub(crate) struct ClassOp {
    /// As written in the decorator (`"+"`, `"[]"`, ...).
    pub op: String,
    /// The number of parameters of the method (distinguishes unary `-`).
    pub arity: usize,
    pub method: String,
}

/// The operators taking one operand besides the receiver.
const BINARY: [&str; 14] = [
    "+", "-", "*", "/", "%", "**", "<<", ">>", ">>>", "&", "|", "^", "==", "<=>",
];

/// Whether a method with `n` parameters can implement `op`; `None` for an
/// unknown operator.
fn arity_ok(op: &str, n: usize) -> Option<bool> {
    Some(match op {
        "[]" => n == 1,
        "[]=" => n == 2,
        "-" => n <= 1,
        "~" | "++" | "--" => n == 0,
        _ if BINARY.contains(&op) => n == 1,
        _ => return None,
    })
}

/// The operator of `op` in `@operator(...)`, for binary operators.
pub(crate) fn binary_key(op: ast::BinaryOp) -> Option<&'static str> {
    use ast::BinaryOp as B;
    Some(match op {
        B::Add => "+",
        B::Sub => "-",
        B::Mul => "*",
        B::Div => "/",
        B::Rem => "%",
        B::Exp => "**",
        B::Shl => "<<",
        B::Shr => ">>",
        B::UShr => ">>>",
        B::BitAnd => "&",
        B::BitOr => "|",
        B::BitXor => "^",
        B::Eq | B::Ne | B::LooseEq | B::LooseNe => "==",
        B::Lt | B::Le | B::Gt | B::Ge => "<=>",
        B::In => return None,
    })
}

impl Checker<'_> {
    /// The operators of class `idx`: its parent's, then those its own
    /// methods declare with `@operator(...)` (replacing inherited ones).
    /// Reports any other decorator. Runs while the class is resolved, in
    /// its namespace.
    pub(crate) fn class_operators(
        &mut self,
        idx: usize,
        decl: &ast::ClassDecl,
        methods: &[MethodInfo],
    ) -> Vec<ClassOp> {
        let mut ops = match self.classes[idx].parent {
            Some(p) => self.classes[p].operators.clone(),
            None => Vec::new(),
        };
        for m in &decl.methods {
            for d in &m.decorators {
                let Some(op) = self.operator_decorator(d) else {
                    self.error(codes::DECORATOR, "decorators are not supported", d.span);
                    continue;
                };
                if m.is_static
                    || !m.type_params.is_empty()
                    || !methods.iter().any(|mi| mi.name == m.name.name)
                {
                    self.error(
                        codes::DECORATOR,
                        "`@operator` applies to non-generic instance methods",
                        d.span,
                    );
                    continue;
                }
                let arity = m.params.len();
                match arity_ok(&op, arity) {
                    None => {
                        self.error(codes::DECORATOR, format!("unknown operator `{op}`"), d.span);
                        continue;
                    }
                    Some(false) => {
                        self.error(
                            codes::DECORATOR,
                            format!("operator `{op}` cannot take {arity} parameter(s)"),
                            d.span,
                        );
                        continue;
                    }
                    Some(true) => {}
                }
                ops.retain(|o| !(o.op == op && o.arity == arity));
                ops.push(ClassOp {
                    op,
                    arity,
                    method: m.name.name.clone(),
                });
            }
        }
        ops
    }

    /// The operator of a decorator `@operator("...")`; `None` for any
    /// other decorator.
    fn operator_decorator(&self, d: &ast::Expr) -> Option<String> {
        let ast::ExprKind::Call {
            callee,
            args,
            type_args,
            optional: false,
        } = &d.kind
        else {
            return None;
        };
        let ast::ExprKind::Ident(id) = &callee.kind else {
            return None;
        };
        let Some(Binding::Func(f)) = self.module_get(&id.name) else {
            return None;
        };
        let FuncSource::Function(i) = self.funcs[f.0 as usize].source else {
            return None;
        };
        let ast::Item::Function(fd) = &self.module.items[i] else {
            return None;
        };
        let (module, name) = fd.native.as_ref()?;
        let prim = self
            .hosts
            .iter()
            .find(|h| h.module.as_deref() == Some(module.as_str()) && h.name == *name)
            .and_then(|h| h.prim);
        if prim != Some(hir::Prim::Operator) || !type_args.is_empty() {
            return None;
        }
        match args.as_slice() {
            [ast::Expr {
                kind: ast::ExprKind::Str(s),
                ..
            }] => Some(s.clone()),
            _ => None,
        }
    }

    /// The class of `ty` and its method implementing `op` with `arity`
    /// parameters.
    pub(crate) fn class_op(&mut self, ty: Ty, op: &str, arity: usize) -> Option<(usize, String)> {
        ty.class()?;
        let c = self.resolved_class_index(ty)?;
        self.classes[c]
            .operators
            .iter()
            .find(|o| o.op == op && o.arity == arity)
            .map(|o| (c, o.method.clone()))
    }

    /// `recv.method(args)` with checked arguments (converted to the
    /// parameter types).
    fn op_call(
        &mut self,
        recv: hir::Expr,
        class: usize,
        method: &str,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let Some(m) = self.classes[class].method(method).cloned() else {
            return error_expr(span);
        };
        let params = self.funcs[m.func.0 as usize].params.clone();
        let ret = self.method_ret(m.func, span);
        let mut all = vec![recv];
        for (a, p) in args.into_iter().zip(params) {
            all.push(self.coerce(a, p));
        }
        let kind = if self.is_virtual(class, m.slot) {
            ExprKind::CallVirtual {
                slot: m.slot,
                args: all,
            }
        } else {
            ExprKind::Call {
                func: self.direct_func(class, m.slot, m.func),
                args: all,
            }
        };
        mk(kind, ret, span)
    }

    /// `a op b` through an operator method of the left operand's class;
    /// the operands back when neither operand's class implements `op`.
    #[allow(clippy::result_large_err)]
    pub(crate) fn operator_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> Result<hir::Expr, (hir::Expr, hir::Expr)> {
        let Some(key) = binary_key(op) else {
            return Err((l, r));
        };
        let Some((class, method)) = self.class_op(l.ty, key, 1) else {
            if self.class_op(r.ty, key, 1).is_some() {
                if l.ty != Ty::Error {
                    self.bad_operands(op, l.ty, r.ty, span);
                }
                return Ok(error_expr(span));
            }
            return Err((l, r));
        };
        let param = self.classes[class]
            .method(&method)
            .and_then(|m| self.funcs[m.func.0 as usize].params.first().copied())
            .unwrap_or(Ty::Error);
        if r.ty != Ty::Error && !self.can_coerce_to(r.ty, param) {
            self.bad_operands(op, l.ty, r.ty, span);
            return Ok(error_expr(span));
        }
        let call = self.op_call(l, class, &method, vec![r], span);
        use ast::BinaryOp as B;
        Ok(match op {
            B::Eq | B::LooseEq => self.coerce(call, Ty::Bool),
            B::Ne | B::LooseNe => {
                let eq = self.coerce(call, Ty::Bool);
                mk(
                    ExprKind::Unary {
                        op: hir::UnOp::Not,
                        expr: Box::new(eq),
                    },
                    Ty::Bool,
                    span,
                )
            }
            B::Lt | B::Le | B::Gt | B::Ge => {
                let c = self.coerce(call, Ty::I32);
                let cmp = match op {
                    B::Lt => CmpOp::Lt,
                    B::Le => CmpOp::Le,
                    B::Gt => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                mk(
                    ExprKind::Compare {
                        op: cmp,
                        lhs: Box::new(c),
                        rhs: Box::new(mk(ExprKind::Const(hir::Const::I32(0)), Ty::I32, span)),
                    },
                    Ty::Bool,
                    span,
                )
            }
            _ => call,
        })
    }

    /// `-x` / `~x` (`op` is `"-"` or `"~"`) through an operator method;
    /// the operand back when its class has none.
    #[allow(clippy::result_large_err)]
    pub(crate) fn operator_unary(
        &mut self,
        op: &str,
        x: hir::Expr,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        match self.class_op(x.ty, op, 0) {
            Some((class, method)) => Ok(self.op_call(x, class, &method, Vec::new(), span)),
            None => Err(x),
        }
    }

    /// `x++` / `x--` on a value of a class implementing `"++"` / `"--"`:
    /// the next value of `old`.
    pub(crate) fn operator_step(
        &mut self,
        old: hir::Expr,
        increment: bool,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let op = if increment { "++" } else { "--" };
        match self.class_op(old.ty, op, 0) {
            Some((class, method)) => Ok(self.op_call(old, class, &method, Vec::new(), span)),
            None => Err(old),
        }
    }

    /// The new value of `old` (of type `ty`) for `++` / `--`: `old + 1`
    /// for numbers, the class's `"++"` / `"--"` method otherwise; `None`
    /// (reported) when neither applies.
    pub(crate) fn step_expr(
        &mut self,
        old: &ast::Expr,
        ty: Ty,
        increment: bool,
        span: Span,
    ) -> Option<ast::Expr> {
        if ty.is_numeric() {
            let op = if increment {
                ast::BinaryOp::Add
            } else {
                ast::BinaryOp::Sub
            };
            return Some(e(
                ast::ExprKind::Binary {
                    op,
                    lhs: Box::new(old.clone()),
                    rhs: Box::new(number(1, span)),
                },
                span,
            ));
        }
        let op = if increment { "++" } else { "--" };
        if let Some((_, method)) = self.class_op(ty, op, 0) {
            return Some(e(
                ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(member(old, &method, span)),
                    type_args: Vec::new(),
                    args: Vec::new(),
                },
                span,
            ));
        }
        if ty != Ty::Error {
            self.error(
                codes::BAD_OPERANDS,
                format!("`++`/`--` needs a numeric variable, found `{ty}`"),
                span,
            );
        }
        None
    }

    /// `o[i]` through the `"[]"` method of `obj`'s class; `obj` back when
    /// it has none.
    #[allow(clippy::result_large_err)]
    pub(crate) fn index_op_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        index: &ast::Expr,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        match self.class_op(obj.ty, "[]", 1) {
            Some((class, method)) => {
                let id = ident(&method, span);
                Ok(self.instance_call(ctx, obj, class, &id, std::slice::from_ref(index), span))
            }
            None => Err(obj),
        }
    }

    /// Assignments (and `++` / `--`) to `o[i]` with `o` of a class
    /// implementing `"[]="`; `None` when `target` is something else.
    pub(crate) fn index_op_write(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        write: Write,
        span: Span,
    ) -> Option<hir::Expr> {
        let ast::ExprKind::Index {
            object,
            index,
            optional: false,
        } = &target.kind
        else {
            return None;
        };
        let mut stmts = Vec::new();
        // The receiver's type first: paths are typed without evaluating
        // them; anything else goes to a temporary.
        let ty = match self.path_of(ctx, object) {
            Some((_, t)) => t,
            None => {
                let obj = self.check_expr(ctx, object, None);
                if obj.ty == Ty::Error {
                    if let Write::Assign(_, v) = write {
                        self.check_expr(ctx, v, None);
                    }
                    return Some(error_expr(span));
                }
                let ty = obj.ty;
                let tmp = self.bind_temp(ctx, obj, &mut stmts);
                if self.class_op(ty, "[]=", 2).is_some() || self.class_op(ty, "[]", 1).is_some() {
                    return Some(self.write_index_op(ctx, tmp, index, write, stmts, span));
                }
                let target = e(
                    ast::ExprKind::Index {
                        object: Box::new(tmp),
                        index: index.clone(),
                        optional: false,
                    },
                    target.span,
                );
                let value = match write {
                    Write::Assign(op, v) => self.assign(ctx, op, &target, v, span),
                    Write::Update { increment, prefix } => {
                        self.update(ctx, &target, increment, prefix, span)
                    }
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
        if self.class_op(ty, "[]=", 2).is_none() && self.class_op(ty, "[]", 1).is_none() {
            return None;
        }
        let obj = self.check_expr(ctx, object, None);
        let recv = self.bind_temp(ctx, obj, &mut stmts);
        Some(self.write_index_op(ctx, recv, index, write, stmts, span))
    }

    /// Calls the `"[]="` method of `recv` (a temporary) with the index
    /// and the new value; the result is the value assigned, or for
    /// postfix `++` / `--` the old value.
    fn write_index_op(
        &mut self,
        ctx: &mut FnCtx,
        recv: ast::Expr,
        index: &ast::Expr,
        write: Write,
        mut stmts: Vec<hir::Stmt>,
        span: Span,
    ) -> hir::Expr {
        let recv_ty = self.check_expr(ctx, &recv, None).ty;
        let Some((class, method)) = self.class_op(recv_ty, "[]=", 2) else {
            self.error(
                codes::ASSIGN_CONST,
                format!("an element of `{recv_ty}` cannot be assigned (read-only)"),
                span,
            );
            self.check_expr(ctx, index, None);
            if let Write::Assign(_, v) = write {
                self.check_expr(ctx, v, None);
            }
            return error_expr(span);
        };
        let params = self.classes[class]
            .method(&method)
            .map(|m| self.funcs[m.func.0 as usize].params.clone())
            .unwrap_or_default();
        let (key_ty, value_ty) = match params.as_slice() {
            [k, v] => (*k, *v),
            _ => (Ty::Error, Ty::Error),
        };
        let key = self.check_expr_coerce(ctx, index, key_ty);
        let key = self.bind_temp(ctx, key, &mut stmts);
        let read = e(
            ast::ExprKind::Index {
                object: Box::new(recv.clone()),
                index: Box::new(key.clone()),
                optional: false,
            },
            span,
        );
        let (new, old) = match write {
            Write::Assign(None, v) => (v.clone(), None),
            Write::Assign(Some(op), v) => (
                e(
                    ast::ExprKind::Binary {
                        op,
                        lhs: Box::new(read),
                        rhs: Box::new(v.clone()),
                    },
                    span,
                ),
                None,
            ),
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
        let value = self.check_expr_coerce(ctx, &new, value_ty);
        let value = self.bind_temp(ctx, value, &mut stmts);
        let call = e(
            ast::ExprKind::Call {
                optional: false,
                callee: Box::new(member(&recv, &method, span)),
                type_args: Vec::new(),
                args: vec![key, value.clone()],
            },
            span,
        );
        let call = self.check_expr(ctx, &call, None);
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

    /// `place` with its object (and index) held in temporaries, so that it
    /// can be read and then assigned evaluating them once.
    fn stable_place(&mut self, ctx: &mut FnCtx, place: Place, stmts: &mut Vec<hir::Stmt>) -> Place {
        match place {
            Place::Elem { array, index } => Place::Elem {
                array: Box::new(self.temp(ctx, *array, stmts)),
                index: Box::new(self.temp(ctx, *index, stmts)),
            },
            Place::Field {
                object,
                class,
                field,
            } => Place::Field {
                object: Box::new(self.temp(ctx, *object, stmts)),
                class,
                field,
            },
            Place::IfaceField {
                object,
                iface,
                member,
            } => Place::IfaceField {
                object: Box::new(self.temp(ctx, *object, stmts)),
                iface,
                member,
            },
            p => p,
        }
    }

    /// `place = next` in `stmts`, with `next` held in a temporary (the
    /// result).
    fn store_next(
        &mut self,
        ctx: &mut FnCtx,
        place: Place,
        ty: Ty,
        next: hir::Expr,
        stmts: &mut Vec<hir::Stmt>,
        span: Span,
    ) -> hir::Expr {
        let next = self.coerce(next, ty);
        let next = self.temp(ctx, next, stmts);
        stmts.push(hir::Stmt::Expr(mk(
            ExprKind::Assign {
                place,
                value: Box::new(next.clone()),
            },
            ty,
            span,
        )));
        next
    }

    /// `x++` and friends on a variable or element of a non-numeric type
    /// `ty`: through the `"++"` / `"--"` method of its class.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn operator_update(
        &mut self,
        ctx: &mut FnCtx,
        place: Place,
        ty: Ty,
        increment: bool,
        prefix: bool,
        target_span: Span,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let place = self.stable_place(ctx, place, &mut stmts);
        let old = mk(ExprKind::Load(place.clone()), ty, span);
        let old = self.temp(ctx, old, &mut stmts);
        let Ok(next) = self.operator_step(old.clone(), increment, span) else {
            self.error(
                codes::BAD_OPERANDS,
                format!("`++`/`--` needs a numeric variable, found `{ty}`"),
                target_span,
            );
            return error_expr(span);
        };
        let next = self.store_next(ctx, place, ty, next, &mut stmts, span);
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(if prefix { next } else { old }),
            },
            ty,
            span,
        )
    }

    /// `x op= v` on a variable or element of type `ty`, whose class
    /// implements `op`.
    pub(crate) fn operator_compound(
        &mut self,
        ctx: &mut FnCtx,
        place: Place,
        ty: Ty,
        op: ast::BinaryOp,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let place = self.stable_place(ctx, place, &mut stmts);
        let old = mk(ExprKind::Load(place.clone()), ty, span);
        let v = self.check_expr(ctx, value, None);
        let next = match self.operator_binary(op, old, v, span) {
            Ok(e) => e,
            Err(_) => error_expr(span),
        };
        if next.ty == Ty::Error {
            return next;
        }
        let next = self.store_next(ctx, place, ty, next, &mut stmts, span);
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(next),
            },
            ty,
            span,
        )
    }
}
