//! Assignments, plain and compound, and the places they write.

use super::ops::bin_op;
use crate::{
    diagnostics::{codes, names::setter, Diagnostic, Span},
    hir,
    hir::{ExprKind, Lit, Place, Ty},
    syntax::ast,
    types::{
        accessor::Write,
        class::StaticMember,
        destructure::{e, prelude_call},
        evolve,
        hir_build::{error_expr, mk, seq},
        narrow::NKey,
        prelude::PreludeFn,
        Binding, Checker, FnCtx,
    },
};

/// `lhs op rhs`.
fn binary(op: ast::BinaryOp, lhs: &ast::Expr, rhs: &ast::Expr, span: Span) -> ast::Expr {
    let (lhs, rhs) = (Box::new(lhs.clone()), Box::new(rhs.clone()));
    e(ast::ExprKind::Binary { op, lhs, rhs }, span)
}

/// `target op= value` with a logical operator: `target op (target = value)`.
fn assign_missing(
    op: ast::LogicalOp,
    target: &ast::Expr,
    value: &ast::Expr,
    span: Span,
) -> ast::Expr {
    let lhs = Box::new(target.clone());
    let set = ast::ExprKind::Assign {
        op: None,
        target: lhs.clone(),
        value: Box::new(value.clone()),
    };
    let rhs = Box::new(e(set, span));
    e(ast::ExprKind::Logical { op, lhs, rhs }, span)
}

impl Checker<'_> {
    /// The type of a computed key `k` with its literal types kept (`c ?
    /// "paddingLeft" : "paddingRight"`), checked without effects.
    pub(super) fn key_literal_type(&mut self, ctx: &mut FnCtx, k: &ast::Expr) -> Ty {
        let (t, _) = self.speculate(|c| {
            let saved = std::mem::replace(&mut c.infer_literals, true);
            let t = c.check_expr(ctx, k, None).ty;
            c.infer_literals = saved;
            t
        });
        t
    }

    /// The names `k` may be and the type of the properties, for `o[k]` with
    /// `k` a union of string literals naming properties of `o` of one type,
    /// both read without effects.
    fn literal_keys(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        index: &ast::Expr,
    ) -> Option<(Vec<String>, Ty)> {
        if !crate::types::defaults::simple_operand(object)
            || !crate::types::defaults::simple_operand(index)
        {
            return None;
        }
        let (ot, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
        if !(ot.is_structural() || self.class_index(ot).is_some())
            || ot.elem().is_some()
            || ot.dict_value().is_some()
            || crate::types::typeops::tuple_elems(ot).is_some()
        {
            return None;
        }
        let it = self.key_literal_type(ctx, index);
        let (base, values) = it.literals()?;
        if base != Ty::Str {
            return None;
        }
        let keys: Vec<String> = values
            .into_iter()
            .map(|v| match v {
                Lit::Str(s) => Some(s),
                _ => None,
            })
            .collect::<Option<_>>()?;
        let fields = self.fields_of(ot)?;
        let tys: Vec<Ty> = keys
            .iter()
            .map(|k| fields.iter().find(|f| f.0 == *k).map(|f| f.1))
            .collect::<Option<_>>()?;
        let t = tys[0];
        tys.iter().all(|x| *x == t).then_some((keys, t))
    }

    /// `o[k]` where only the run knows which property of `o` that is, `k` an
    /// `any` value or one of several names of properties with different types:
    /// the target `(o as any)[k]`, which checks what is written against the
    /// property, and the type of the values (`None`: any).
    fn run_time_key(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
    ) -> Option<(ast::Expr, Option<Ty>)> {
        let ast::ExprKind::Index {
            object,
            index,
            optional: false,
        } = &target.kind
        else {
            return None;
        };
        let (of, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
        if !(of.is_structural() || self.class_index(of).is_some())
            || of.elem().is_some()
            || of.dict_value().is_some()
            || crate::types::typeops::tuple_elems(of).is_some()
            || self.index_type(of).is_some()
        {
            return None;
        }
        let key = self.key_literal_type(ctx, index);
        let ty = if key == Ty::Any {
            None
        } else {
            let (_, keys) = key.literals()?;
            let fields = self.fields_of(of)?;
            let of_key = |k: &Lit| match k {
                Lit::Str(s) => fields.iter().find(|f| f.0 == *s).map(|f| f.1),
                _ => None,
            };
            Some(Ty::union(
                keys.iter().map(of_key).collect::<Option<Vec<_>>>()?,
            ))
        };
        let any = ast::TypeExpr::Internal(Ty::Any.to_raw(), object.span);
        let object = e(
            ast::ExprKind::As {
                expr: object.clone(),
                ty: any,
            },
            object.span,
        );
        let kind = ast::ExprKind::Index {
            object: Box::new(object),
            index: index.clone(),
            optional: false,
        };
        Some((e(kind, target.span), ty))
    }

    /// Whether `target` is an `o[k]` of [`Checker::literal_keys`], which is
    /// updated as `o[k] = o[k] + v`.
    fn is_literal_key_target(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> bool {
        match &target.kind {
            ast::ExprKind::Index {
                object,
                index,
                optional: false,
            } => self.literal_keys(ctx, object, index).is_some(),
            _ => false,
        }
    }

    /// `o[k] = v` with `k` a union of string literals naming properties of
    /// `o` of one type (`loaded[name] = sound`): `k === "a" ? (o.a = v) :
    /// ...`, `o` and `k` evaluated once (variables or property reads).
    pub(super) fn literal_key_assign(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        index: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> Option<hir::Expr> {
        let (keys, t) = self.literal_keys(ctx, object, index)?;
        let mut stmts = Vec::with_capacity(3);
        let o = self.check_expr(ctx, object, None);
        let o = self.bind_temp(ctx, o, &mut stmts);
        let k = self.check_expr(ctx, index, None);
        let k = self.bind_temp(ctx, k, &mut stmts);
        let v = self.check_expr_coerce(ctx, value, t);
        let v = self.bind_temp(ctx, v, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let store = |key: &str| {
            ex(ast::ExprKind::Assign {
                op: None,
                target: Box::new(ex(ast::ExprKind::Member {
                    object: Box::new(o.clone()),
                    property: ast::Ident {
                        name: key.to_string(),
                        span,
                    },
                    optional: false,
                })),
                value: Box::new(v.clone()),
            })
        };
        let (last, rest) = keys.split_last()?;
        let test = |key: &str| {
            ex(ast::ExprKind::Binary {
                op: ast::BinaryOp::Eq,
                lhs: Box::new(k.clone()),
                rhs: Box::new(ex(ast::ExprKind::Str(key.to_string()))),
            })
        };
        // (One of them runs: what is known after all of them is.)
        let before = ctx.narrow.clone();
        let last = self.check_expr(ctx, &store(last), None);
        let mut others = Vec::new();
        for key in rest {
            let known = std::mem::replace(&mut ctx.narrow, before.clone());
            others.push((test(key), self.check_expr(ctx, &store(key), None)));
            ctx.join(known);
        }
        // (A key that is missing, `undefined as K`, is not the last one: the
        // property it names is written. Without a place, as the program has
        // no write of an `any` value there to warn of.)
        let made = |kind| ast::Expr {
            kind,
            span: Span::default(),
        };
        let any = |x: &ast::Expr| {
            made(ast::ExprKind::As {
                expr: Box::new(x.clone()),
                ty: ast::TypeExpr::Internal(Ty::Any.to_raw(), Span::default()),
            })
        };
        let write = made(ast::ExprKind::Assign {
            op: None,
            target: Box::new(made(ast::ExprKind::Index {
                object: Box::new(any(&o)),
                index: Box::new(k.clone()),
                optional: false,
            })),
            value: Box::new(any(&v)),
        });
        let known = std::mem::replace(&mut ctx.narrow, before);
        let write = self.check_expr(ctx, &write, None);
        ctx.join(known);
        let [key, written] = [&k, &v].map(|x| self.check_expr(ctx, x, None));
        let ty = last.ty;
        let written = self.coerce(written, ty);
        let missing = seq(vec![hir::Stmt::Expr(write)], written, ty, span);
        let last = self.unless_missing(key, missing, last);
        let value = self.one_of(ctx, others, last, span);
        let ty = value.ty;
        Some(seq(stmts, value, ty, span))
    }

    /// `t op= v` and `t++` where `t` is an `any` place or a property of an
    /// `any` value: read, combined and written back as `any` (design doc
    /// 11.17); the receiver and key are evaluated once. `None` for other
    /// targets.
    fn any_compound(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        write: Write,
        span: Span,
    ) -> Option<hir::Expr> {
        use crate::types::prelude::PreludeFn;
        if matches!(write, Write::Assign(None, _)) {
            return None;
        }
        let mut stmts = Vec::new();
        let is_any = |c: &mut Self, ctx: &mut FnCtx, x: &ast::Expr| {
            c.path_of(ctx, x)
                .is_some_and(|(_, t)| matches!(t, Ty::Any | Ty::AnyFunction))
        };
        let target = match &target.kind {
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } if is_any(self, ctx, object) => {
                let o = self.check_expr(ctx, object, None);
                let o = self.bind_temp(ctx, o, &mut stmts);
                e(
                    ast::ExprKind::Member {
                        object: Box::new(o),
                        property: property.clone(),
                        optional: false,
                    },
                    target.span,
                )
            }
            ast::ExprKind::Index {
                object,
                index,
                optional: false,
            } if is_any(self, ctx, object) => {
                let o = self.check_expr(ctx, object, None);
                let o = self.bind_temp(ctx, o, &mut stmts);
                let k = self.check_expr(ctx, index, None);
                let k = self.bind_temp(ctx, k, &mut stmts);
                e(
                    ast::ExprKind::Index {
                        object: Box::new(o),
                        index: Box::new(k),
                        optional: false,
                    },
                    target.span,
                )
            }
            _ if is_any(self, ctx, target) => target.clone(),
            _ => return None,
        };
        let value = match write {
            Write::Assign(Some(op), v) => {
                let rhs = e(
                    ast::ExprKind::Binary {
                        op,
                        lhs: Box::new(target.clone()),
                        rhs: Box::new(v.clone()),
                    },
                    span,
                );
                self.assign(ctx, None, &target, &rhs, span)
            }
            Write::Assign(None, _) => unreachable!(),
            Write::Update { increment, prefix } => {
                let cur = self.check_expr(ctx, &target, None);
                let old = self.call_prelude_fn_hir(PreludeFn::ToNumber, &[], vec![cur], span);
                let old = self.bind_temp(ctx, old, &mut stmts);
                let one = e(
                    ast::ExprKind::Number {
                        value: 1.0,
                        is_int: false,
                    },
                    span,
                );
                let next = e(
                    ast::ExprKind::Binary {
                        op: if increment {
                            ast::BinaryOp::Add
                        } else {
                            ast::BinaryOp::Sub
                        },
                        lhs: Box::new(old.clone()),
                        rhs: Box::new(one),
                    },
                    span,
                );
                let next = self.check_expr(ctx, &next, None);
                let next = self.bind_temp(ctx, next, &mut stmts);
                let set = self.assign(ctx, None, &target, &next, span);
                stmts.push(hir::Stmt::Expr(set));
                self.check_expr(ctx, if prefix { &next } else { &old }, None)
            }
        };
        if stmts.is_empty() {
            return Some(value);
        }
        let ty = value.ty;
        Some(seq(stmts, value, ty, span))
    }

    /// `x++`, `--x`, ...
    pub(crate) fn update(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        increment: bool,
        prefix: bool,
        span: Span,
    ) -> hir::Expr {
        let global = self.global_target(ctx, target);
        if let Some(t) = global.or_else(|| self.ns_rewrite(ctx, target)) {
            return self.update(ctx, &t, increment, prefix, span);
        }
        if self.is_literal_key_target(ctx, target) {
            return self.update_by_assign(ctx, target, target, increment, prefix, span);
        }
        if let ast::ExprKind::Ident(id) = &target.kind {
            if self.resolve_name(ctx, &id.name).is_none() {
                if let Some((of, get_f, set_f, elem_ty)) = self.captured_by_class_mut(ctx, &id.name)
                {
                    if !elem_ty.is_numeric() && elem_ty != Ty::Error {
                        self.error(
                            codes::BAD_OPERANDS,
                            format!("`++`/`--` needs a numeric variable, found `{elem_ty}`"),
                            target.span,
                        );
                        return error_expr(span);
                    }
                    let mut stmts = Vec::new();
                    let get_call = e(
                        ast::ExprKind::Call {
                            optional: false,
                            callee: Box::new(e(
                                ast::ExprKind::Member {
                                    object: Box::new(e(of.clone(), span)),
                                    property: ast::Ident { name: get_f, span },
                                    optional: false,
                                },
                                span,
                            )),
                            type_args: Vec::new(),
                            args: Vec::new(),
                        },
                        span,
                    );
                    let cur = self.check_expr(ctx, &get_call, None);
                    let old_ref = self.bind_temp(ctx, cur, &mut stmts);
                    let one = e(
                        ast::ExprKind::Number {
                            value: 1.0,
                            is_int: true,
                        },
                        span,
                    );
                    let next_ast = e(
                        ast::ExprKind::Binary {
                            op: if increment {
                                ast::BinaryOp::Add
                            } else {
                                ast::BinaryOp::Sub
                            },
                            lhs: Box::new(old_ref.clone()),
                            rhs: Box::new(one),
                        },
                        span,
                    );
                    let next_hir = self.check_expr_coerce(ctx, &next_ast, elem_ty);
                    let next_ref = self.bind_temp(ctx, next_hir, &mut stmts);
                    let set_call = e(
                        ast::ExprKind::Call {
                            optional: false,
                            callee: Box::new(e(
                                ast::ExprKind::Member {
                                    object: Box::new(e(of.clone(), span)),
                                    property: ast::Ident { name: set_f, span },
                                    optional: false,
                                },
                                span,
                            )),
                            type_args: Vec::new(),
                            args: vec![next_ref.clone()],
                        },
                        span,
                    );
                    let set_hir = self.check_expr(ctx, &set_call, None);
                    stmts.push(hir::Stmt::Expr(set_hir));
                    let res = self.check_expr(ctx, if prefix { &next_ref } else { &old_ref }, None);
                    return seq(stmts, res, elem_ty, span);
                }
            }
        }
        let mut stmts = Vec::new();
        if let Some((target, _)) = self.union_target(ctx, target, &mut stmts) {
            let value = self.update(ctx, &target, increment, prefix, span);
            self.forget_target(ctx, &target);
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        if let Some(target) = self.once(ctx, target, &mut stmts) {
            let value = self.update(ctx, &target, increment, prefix, span);
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        if self.is_dict_entry(ctx, target) {
            return self.update_by_assign(ctx, target, target, increment, prefix, span);
        }
        if let Some((target, _)) = self.run_time_key(ctx, target) {
            return self.update(ctx, &target, increment, prefix, span);
        }
        let write = Write::Update { increment, prefix };
        if let Some(e) = self.any_compound(ctx, target, write, span) {
            return e;
        }
        if let Some(e) = self.index_op_write(ctx, target, write, span) {
            return e;
        }
        if self.narrowed_property(ctx, target) {
            return self.update_by_assign(ctx, target, target, increment, prefix, span);
        }
        if let Some(e) = self.accessor_write(ctx, target, write, span) {
            self.forget_target(ctx, target);
            return e;
        }
        let Some((place, ty)) = self.place(ctx, target) else {
            return error_expr(span);
        };
        if self.reads_narrowed(ctx, target, ty) {
            return self.update_by_assign(ctx, target, target, increment, prefix, span);
        }
        if self.is_number_or_bigint(ty) {
            return self.update_by_assign(ctx, target, target, increment, prefix, span);
        }
        self.forget_target(ctx, target);
        if !ty.is_numeric() && ty != Ty::Error {
            return self.operator_update(ctx, place, ty, increment, prefix, target.span, span);
        }
        mk(
            ExprKind::Update {
                place,
                increment,
                prefix,
            },
            ty,
            span,
        )
    }

    /// `x!++`: `x = x! + 1`.
    pub(crate) fn update_asserted(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        increment: bool,
        prefix: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let once = self.once(ctx, target, &mut stmts);
        let target = once.as_ref().unwrap_or(target);
        let read = e(ast::ExprKind::NonNull(Box::new(target.clone())), span);
        let value = self.update_by_assign(ctx, target, &read, increment, prefix, span);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// `x++` as `x = x + 1`, with `read` what reads `x`: of an entry of a
    /// dictionary, or a variable or property read at another type than it
    /// is written.
    fn update_by_assign(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        read: &ast::Expr,
        increment: bool,
        prefix: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let mut cur = self.check_expr(ctx, read, None);
        if cur.ty == Ty::Any {
            let number = crate::types::prelude::PreludeFn::ToNumber;
            cur = self.call_prelude_fn_hir(number, &[], vec![cur], span);
        }
        let ty = cur.ty;
        let mixed = self.is_number_or_bigint(ty);
        let bigint = self.is_bigint(ty);
        if !ty.is_numeric() && ty != Ty::Any && !mixed && !bigint {
            if ty != Ty::Error {
                self.error(
                    codes::BAD_OPERANDS,
                    format!("`++`/`--` needs a numeric variable, found `{ty}`"),
                    target.span,
                );
            }
            return error_expr(span);
        }
        let old = self.bind_temp(ctx, cur, &mut stmts);
        let step = |one: ast::ExprKind| {
            let op = match increment {
                true => ast::BinaryOp::Add,
                false => ast::BinaryOp::Sub,
            };
            let (lhs, rhs) = (Box::new(old.clone()), Box::new(e(one, span)));
            e(ast::ExprKind::Binary { op, lhs, rhs }, span)
        };
        let number = step(ast::ExprKind::Number {
            value: 1.0,
            is_int: true,
        });
        let next = match (mixed, bigint) {
            (false, false) => number,
            (false, true) => step(ast::ExprKind::BigInt("1".into())),
            // (Which it is, that says when it runs.)
            (true, _) => {
                let kind = ast::ExprKind::Unary {
                    op: ast::UnaryOp::TypeOf,
                    expr: Box::new(old.clone()),
                };
                let is_bigint = ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(e(kind, span)),
                    rhs: Box::new(e(ast::ExprKind::Str("bigint".into()), span)),
                };
                let kind = ast::ExprKind::Cond {
                    cond: Box::new(e(is_bigint, span)),
                    then: Box::new(step(ast::ExprKind::BigInt("1".into()))),
                    else_: Box::new(number),
                };
                e(kind, span)
            }
        };
        let next = self.check_expr_coerce(ctx, &next, ty);
        let next = self.bind_temp(ctx, next, &mut stmts);
        let set = self.assign(ctx, None, target, &next, span);
        stmts.push(hir::Stmt::Expr(set));
        let res = self.check_expr(ctx, if prefix { &next } else { &old }, None);
        seq(stmts, res, ty, span)
    }

    /// Whether `t` is a union of `bigint` and number types.
    fn is_number_or_bigint(&self, t: Ty) -> bool {
        let one = |m: &Ty| m.is_numeric() || self.is_bigint(*m);
        t.is_union() && t.members().iter().all(one)
    }

    /// Whether `target` is a property known not to be `null` / `undefined`
    /// here, though it may hold them.
    fn narrowed_property(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> bool {
        let (key, known) = match self.path_of(ctx, target) {
            Some((key @ NKey::Field(..), t)) if ctx.known(&key).is_some() => (key, t),
            _ => return false,
        };
        let facts = (ctx.narrow.remove(&key), ctx.inherited.remove(&key));
        let declared = self.path_of(ctx, target);
        ctx.narrow.extend(facts.0.map(|t| (key.clone(), t)));
        ctx.inherited.extend(facts.1.map(|t| (key, t)));
        !known.is_nullable() && declared.is_some_and(|(_, t)| t.is_nullable())
    }

    /// Whether `target`, a variable or property of declared type `ty`, is
    /// read as a type without the `null` / `undefined` it may hold: narrowed
    /// (`let x: number | null`, after `x != null`), or declared so again by
    /// a subclass.
    fn reads_narrowed(&mut self, ctx: &mut FnCtx, target: &ast::Expr, ty: Ty) -> bool {
        ty.is_nullable()
            && matches!(
                target.kind,
                ast::ExprKind::Ident(_)
                    | ast::ExprKind::Member {
                        optional: false,
                        ..
                    }
            )
            && self.path_of(ctx, target).is_some_and(|(key, t)| {
                let t = ctx.known(&key).unwrap_or(t);
                t != ty && !t.is_nullable()
            })
    }

    /// Resolves an assignable name.
    fn place(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> Option<(Place, Ty)> {
        if let ast::ExprKind::Chain(_) = &target.kind {
            self.error(
                codes::INVALID_TARGET,
                "an optional chain cannot be assigned to",
                target.span,
            );
            return None;
        }
        if let ast::ExprKind::Index { object, index, .. } = &target.kind {
            // Tuple index assignment `t[0] = v` and static/enum/symbol computed
            // key assignment `o[KEY] = v` / `o[SYM] = v`.
            if let Some(prop_name) = self.static_prop_key(ctx, index) {
                if let Some((_, obj_ty)) = self.path_of(ctx, object) {
                    if obj_ty.is_structural() || self.class_index(obj_ty).is_some() {
                        let prop = ast::Ident {
                            name: prop_name,
                            span: index.span,
                        };
                        return self.member_place(ctx, object, &prop, target.span);
                    }
                }
            }
            let obj = self.check_expr(ctx, object, None);
            if obj.ty.is_structural() || self.class_index(obj.ty).is_some() {
                if let Some(prop_name) = self.static_prop_key(ctx, index) {
                    let prop = ast::Ident {
                        name: prop_name,
                        span: index.span,
                    };
                    return self.member_place(ctx, object, &prop, target.span);
                }
            }
            let idx = self.check_index(ctx, index);
            if let Some(elem) = obj.ty.elem() {
                self.note_values_written(&obj, elem, target.span);
            }
            return match obj.ty {
                Ty::Error => None,
                t if t.is_readonly_array() => {
                    self.diags.push(
                        Diagnostic::error(
                            codes::INVALID_TARGET,
                            format!("the elements of `{t}` are only read"),
                        )
                        .with_span(target.span)
                        .with_help("copy it into an array first: `const b = [...a];`"),
                    );
                    None
                }
                t if t.elem().is_some() => Some((
                    Place::Elem {
                        array: Box::new(obj),
                        index: Box::new(idx),
                    },
                    t.elem().unwrap(),
                )),
                // A tuple stored as an array at an index not known at
                // compile time (`next[handle * 2] = x`): an element of the
                // array, of the union of the tuple's element types.
                t if t.tuple_array().is_some() => {
                    let arr = t.tuple_array().expect("tuple stored as an array");
                    let mut obj = obj;
                    obj.ty = arr;
                    Some((
                        Place::Elem {
                            array: Box::new(obj),
                            index: Box::new(idx),
                        },
                        arr.elem().expect("array type"),
                    ))
                }
                Ty::Str => {
                    self.error(
                        codes::INVALID_TARGET,
                        "strings are immutable; their bytes cannot be assigned",
                        target.span,
                    );
                    None
                }
                t => {
                    self.error(
                        codes::NOT_INDEXABLE,
                        format!("a value of type `{t}` cannot be indexed"),
                        object.span,
                    );
                    None
                }
            };
        }
        if let ast::ExprKind::Member {
            object, property, ..
        } = &target.kind
        {
            return self.member_place(ctx, object, property, target.span);
        }
        let ast::ExprKind::Ident(id) = &target.kind else {
            self.error(
                codes::INVALID_TARGET,
                "invalid assignment target",
                target.span,
            );
            return None;
        };
        match self.resolve_name(ctx, &id.name) {
            Some(Binding::Captured(i)) => self.capture_place(ctx, i, id),
            Some(Binding::SelfFn) => {
                self.assign_const(id);
                None
            }
            Some(Binding::Local { id: local, mutable }) => {
                if !mutable {
                    self.assign_const(id);
                    return None;
                }
                Some((Place::Local(local), ctx.locals[local.0 as usize].ty))
            }
            Some(Binding::Global {
                id: global,
                mutable,
            }) => {
                if !mutable {
                    self.assign_const(id);
                    return None;
                }
                // Reuse the checks of a plain read (type known, declared).
                let read = self.ident(ctx, id);
                if read.ty == Ty::Error {
                    return None;
                }
                let known = self.globals[global.0 as usize].ty;
                // (Or found on demand, see `global_type_on_demand`.)
                let known = known.or_else(|| self.on_demand_types.get(&global).copied());
                let declared = known.unwrap_or(Ty::Error);
                Some((Place::Global(global), declared))
            }
            Some(
                Binding::Func(_)
                | Binding::Host(_)
                | Binding::Class(_)
                | Binding::Interface(_)
                | Binding::Alias(_)
                | Binding::Enum(_)
                | Binding::Namespace(_)
                | Binding::HostNamespace(_)
                | Binding::HostClass(_),
            ) => {
                self.error(
                    codes::INVALID_TARGET,
                    format!("cannot assign to `{}`", id.name),
                    id.span,
                );
                None
            }
            None => {
                self.error(
                    codes::UNRESOLVED_NAME,
                    format!("cannot find `{}` in this scope", id.name),
                    id.span,
                );
                None
            }
        }
    }

    fn assign_const(&mut self, id: &ast::Ident) {
        self.diags.push(
            Diagnostic::error(
                codes::ASSIGN_CONST,
                format!("cannot assign to `{}` because it is a constant", id.name),
            )
            .with_span(id.span)
            .with_help("declare it with `let` instead of `const`"),
        );
    }

    /// `target` when it is of the global object (`globalThis.x`, or an `x`
    /// that `declare global` declares).
    fn global_target(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> Option<ast::Expr> {
        if let ast::ExprKind::Ident(id) = &target.kind {
            let declared = self.module.global.vars.iter().any(|v| v.0 == id.name);
            if !declared || self.resolve_name(ctx, &id.name).is_some() {
                return None;
            }
            return self.global_var_named(ctx, id, true);
        }
        self.strip_global_this(ctx, target, true)
    }

    /// The type of `target`, a property of the global object: that `declare
    /// global` gives it, or that of the type the object is seen as (`None`:
    /// any).
    fn declared_of_global(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> Option<Ty> {
        let (object, name) = match &target.kind {
            ast::ExprKind::Member {
                object, property, ..
            } => (object, property.name.clone()),
            ast::ExprKind::Index { object, index, .. } => {
                (object, self.static_prop_key(ctx, index)?)
            }
            ast::ExprKind::Ident(id) => return self.global_type(&id.name),
            _ => return None,
        };
        let of = match &object.kind {
            ast::ExprKind::As { ty, .. } => self.resolve_type(ty),
            ast::ExprKind::Ident(id) => match self.lookup(ctx, &id.name) {
                Some(Binding::Global { id, .. }) => self.globals[id.0 as usize].ty?,
                _ => return self.global_type(&name),
            },
            _ => return None,
        };
        let ty = match of.is_dynamic() {
            true => None,
            false => (self.property_type(of, &name))
                .or(of.dict_value())
                .or_else(|| self.index_type(of)),
        };
        ty.filter(|t| !t.is_dynamic() && *t != Ty::Error)
    }

    /// `target = value`, `target` being `set` of the global object.
    fn assign_global(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        set: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        // (`(globalThis as { hook?: F }).hook = (x) => …`: an `F`.)
        let declared = self.declared_of_global(ctx, target).unwrap_or(Ty::Any);
        let mut value = self.check_expr(ctx, value, Some(declared));
        if !value.ty.is_dynamic() {
            let mut members = declared.members().into_iter();
            if let Some(to) = members.find(|m| self.extends_ty(value.ty, *m)) {
                value = self.coerce(value, to);
            }
        }
        let ty = value.ty;
        let mut stmts = Vec::new();
        let value = self.bind_temp(ctx, value, &mut stmts);
        let set = self.assign(ctx, None, set, &value, span);
        stmts.push(hir::Stmt::Expr(set));
        // (What is written as any says nothing of the type.)
        let known = if declared.is_dynamic() { declared } else { ty };
        self.property_written(ctx, target, known);
        let value = self.check_expr(ctx, &value, None);
        seq(stmts, value, ty, span)
    }

    pub(crate) fn assign(
        &mut self,
        ctx: &mut FnCtx,
        op: Option<ast::AssignOp>,
        target: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let global = self.global_target(ctx, target);
        if let Some(t) = global {
            if let Some(ast::AssignOp::Logical(op)) = op {
                let whole = assign_missing(op, target, value, span);
                return self.check_expr(ctx, &whole, None);
            }
            if let (None, ast::ExprKind::Member { .. }) = (op, &t.kind) {
                return self.assign_global(ctx, target, &t, value, span);
            }
            // (A class or a function that cannot have a variable in its
            // place. At run time: what writes it only where it is missing
            // never does.)
            let fixed = match &t.kind {
                ast::ExprKind::Ident(id) => matches!(
                    self.module_get(&id.name),
                    Some(Binding::Class(_) | Binding::Func(_) | Binding::Namespace(_))
                )
                .then_some(id),
                _ => None,
            };
            let (None, Some(id)) = (op, fixed) else {
                return self.assign(ctx, op, &t, value, span);
            };
            let name = id.name.trim_start_matches(ast::GLOBAL_REF);
            let value = self.check_expr(ctx, value, None);
            let name = e(ast::ExprKind::Str(name.to_owned()), span);
            let call = prelude_call("__refuseWrite", vec![name], span);
            let call = self.check_expr(ctx, &call, None);
            return seq(vec![hir::Stmt::Expr(value)], call, Ty::Never, span);
        }
        if let Some(t) = self.ns_rewrite(ctx, target) {
            return self.assign(ctx, op, &t, value, span);
        }
        if op.is_some() {
            let mut stmts = Vec::new();
            if let Some(target) = self.once(ctx, target, &mut stmts) {
                let value = self.assign(ctx, op, &target, value, span);
                let ty = value.ty;
                return seq(stmts, value, ty, span);
            }
        }
        if let Some(e) = self.union_assign(ctx, op, target, value, span) {
            return e;
        }
        let op = match op {
            Some(ast::AssignOp::Logical(op)) => {
                let whole = assign_missing(op, target, value, span);
                return self.check_expr(ctx, &whole, None);
            }
            Some(ast::AssignOp::Asserted(op)) => {
                let read = e(ast::ExprKind::NonNull(Box::new(target.clone())), span);
                let value = binary(op, &read, value, span);
                return self.assign(ctx, None, target, &value, span);
            }
            Some(ast::AssignOp::Binary(op)) => Some(op),
            None => None,
        };
        if let (
            None,
            ast::ExprKind::Index {
                object,
                index,
                optional: false,
            },
        ) = (op, &target.kind)
        {
            if let Some(e) = self.literal_key_assign(ctx, object, index, value, span) {
                return e;
            }
        }
        if let Some(op) = op.filter(|_| self.is_literal_key_target(ctx, target)) {
            let value = binary(op, target, value, span);
            return self.assign(ctx, None, target, &value, span);
        }
        if let Some((place, ty)) = self.run_time_key(ctx, target) {
            let mut stmts = Vec::new();
            let value = match (&value.kind, ty.filter(|_| op.is_none())) {
                // (`o[k] ??= v`: `v` is for the property `k` names.)
                (ast::ExprKind::Logical { op, lhs, rhs }, _) if lhs.span == target.span => {
                    let (op, lhs, rhs) = (*op, Box::new(place.clone()), rhs.clone());
                    e(ast::ExprKind::Logical { op, lhs, rhs }, value.span)
                }
                (_, Some(ty)) => {
                    let value = self.check_expr_coerce(ctx, value, ty);
                    self.bind_temp(ctx, value, &mut stmts)
                }
                _ => value.clone(),
            };
            let op = op.map(ast::AssignOp::Binary);
            let value = self.assign(ctx, op, &place, &value, span);
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        // Mutably captured variable inside a local class (`x = v` / `x += v`).
        if let ast::ExprKind::Ident(id) = &target.kind {
            if self.resolve_name(ctx, &id.name).is_none() {
                if let Some((of, get_f, set_f, elem_ty)) = self.captured_by_class_mut(ctx, &id.name)
                {
                    let rhs_ast = match op {
                        Some(bop) => {
                            let get_call = e(
                                ast::ExprKind::Call {
                                    optional: false,
                                    callee: Box::new(e(
                                        ast::ExprKind::Member {
                                            object: Box::new(e(of.clone(), span)),
                                            property: ast::Ident { name: get_f, span },
                                            optional: false,
                                        },
                                        span,
                                    )),
                                    type_args: Vec::new(),
                                    args: Vec::new(),
                                },
                                span,
                            );
                            e(
                                ast::ExprKind::Binary {
                                    op: bop,
                                    lhs: Box::new(get_call),
                                    rhs: Box::new(value.clone()),
                                },
                                span,
                            )
                        }
                        None => value.clone(),
                    };
                    let mut stmts = Vec::new();
                    let v = self.check_expr_coerce(ctx, &rhs_ast, elem_ty);
                    let v_ref = self.bind_temp(ctx, v, &mut stmts);
                    let set_call = e(
                        ast::ExprKind::Call {
                            optional: false,
                            callee: Box::new(e(
                                ast::ExprKind::Member {
                                    object: Box::new(e(of.clone(), span)),
                                    property: ast::Ident { name: set_f, span },
                                    optional: false,
                                },
                                span,
                            )),
                            type_args: Vec::new(),
                            args: vec![v_ref.clone()],
                        },
                        span,
                    );
                    let set_hir = self.check_expr(ctx, &set_call, None);
                    stmts.push(hir::Stmt::Expr(set_hir));
                    let res = self.check_expr(ctx, &v_ref, None);
                    return seq(stmts, res, elem_ty, span);
                }
            }
        }
        if let Some(op) = op.filter(|_| self.is_dict_entry(ctx, target)) {
            let next = binary(op, target, value, span);
            return self.assign(ctx, None, target, &next, span);
        }
        if let Some(e) = self.any_compound(ctx, target, Write::Assign(op, value), span) {
            return e;
        }
        if let Some(e) = self.index_op_write(ctx, target, Write::Assign(op, value), span) {
            return e;
        }
        if let Some(op) = op.filter(|_| self.narrowed_property(ctx, target)) {
            let next = binary(op, target, value, span);
            return self.assign(ctx, None, target, &next, span);
        }
        if let Some(e) = self.accessor_write(ctx, target, Write::Assign(op, value), span) {
            self.property_written(ctx, target, e.ty);
            return e;
        }
        // `d[k] = value` / `d.k = value` on a dictionary.
        if op.is_none() {
            let parts = match &target.kind {
                ast::ExprKind::Index {
                    object,
                    index,
                    optional: false,
                } => Some((object, Some(index), None)),
                ast::ExprKind::Member {
                    object,
                    property,
                    optional: false,
                } => Some((object, None, Some(property))),
                _ => None,
            };
            if let Some((object, index, property)) = parts {
                if let Some(v) = self.object_ty(ctx, object).and_then(Ty::dict_value) {
                    let dict = self.check_expr(ctx, object, None);
                    self.note_values_written(&dict, v, span);
                    let key = match (index, property) {
                        (Some(i), _) => self.check_dict_key(ctx, i),
                        (_, Some(p)) => mk(
                            ExprKind::Const(hir::Const::Str(p.name.clone())),
                            Ty::Str,
                            p.span,
                        ),
                        _ => unreachable!(),
                    };
                    let value = self.check_expr_coerce(ctx, value, v);
                    self.perf(codes::PERF_DICT, "dictionary update".into(), span, "");
                    let by_name = self.entry_fn(PreludeFn::EntrySet, v, span);
                    return mk(
                        ExprKind::DictSet {
                            dict: Box::new(dict),
                            key: Box::new(key),
                            value: Box::new(value),
                            by_name,
                        },
                        v,
                        span,
                    );
                }
            }
        }
        if op.is_none() {
            if let Some(e) = self.index_write(ctx, target, value, span) {
                return e;
            }
        }
        // `a.name = value` / `a[k] = value` on an `any` value: written at
        // run time (P2001; design doc 11.17).
        if op.is_none() {
            let parts = match &target.kind {
                ast::ExprKind::Member {
                    object,
                    property,
                    optional: false,
                } => Some((object, Err(property))),
                ast::ExprKind::Index {
                    object,
                    index,
                    optional: false,
                } => Some((object, Ok(index))),
                _ => None,
            };
            if let Some((object, key)) = parts {
                if self.object_ty(ctx, object) == Some(Ty::Any) {
                    let obj = self.check_expr(ctx, object, None);
                    let key = match key {
                        Err(p) => {
                            // (A setter that runs then.)
                            self.any_called.insert(p.name.clone());
                            Self::str_const(&p.name, p.span)
                        }
                        Ok(i) => {
                            let key = self.check_expr(ctx, i, None);
                            self.runtime_key(key)
                        }
                    };
                    let literal = matches!(
                        value.kind,
                        ast::ExprKind::Array(_) | ast::ExprKind::Object(_)
                    );
                    let outer = std::mem::replace(&mut self.literal_to_any, literal);
                    let value = self.check_expr(ctx, value, None);
                    self.literal_to_any = outer;
                    self.perf(
                        codes::PERF_ANY_ACCESS,
                        "property of an `any` value written at run time".into(),
                        span,
                        "give the value a type",
                    );
                    return self.any_prim(hir::InstPrim::ReflectSet, vec![obj, key, value], span);
                }
            }
        }
        // `c.p = value` where `c` is a `C & { p: T }` and `C` does not
        // declare `p`: written by name into the object's dynamic area
        // (P2003, design doc 11.17).
        if op.is_none() {
            if let ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } = &target.kind
            {
                let ext = self.path_of(ctx, object).and_then(|(_, t)| {
                    let (base, props) = t.ext_parts()?;
                    if base.elem().is_none() {
                        let c = self.class_index(base)?;
                        if self.classes[c].field(&property.name).is_some() {
                            return None;
                        }
                    }
                    props
                        .iter()
                        .find(|(n, _)| *n == property.name)
                        .map(|(_, pt)| (base, *pt))
                });
                if let Some((base, pt)) = ext {
                    let obj = self.check_expr(ctx, object, None);
                    let value = self.check_expr_for(ctx, value, pt);
                    let written = value.ty;
                    let value = self.coerce_value(ctx, value, pt);
                    self.perf(
                        codes::PERF_DYN_PROP,
                        format!(
                            "property `{}` is not declared by `{base}`; written by name at run time",
                            property.name
                        ),
                        span,
                        "declare the property in the class",
                    );
                    let mut stmts = Vec::new();
                    let tmp = self.bind_temp(ctx, value, &mut stmts);
                    let tmp_v = self.check_expr(ctx, &tmp, None);
                    let key = Self::str_const(&property.name, property.span);
                    let set = self.any_prim(hir::InstPrim::ReflectSet, vec![obj, key, tmp_v], span);
                    stmts.push(hir::Stmt::Expr(set));
                    let result = self.check_expr(ctx, &tmp, None);
                    self.property_written(ctx, target, written);
                    let ty = result.ty;
                    return seq(stmts, result, ty, span);
                }
            }
        }
        // `a.name = value` on an `unknown` value.
        if let ast::ExprKind::Member {
            object,
            optional: false,
            ..
        } = &target.kind
        {
            if self
                .path_of(ctx, object)
                .is_some_and(|(_, t)| t.is_dynamic())
            {
                self.check_expr(ctx, object, None);
                self.error(
                    codes::NO_PROPERTY,
                    "a property of `unknown` cannot be assigned; narrow the value first",
                    span,
                );
                return error_expr(span);
            }
        }
        let Some((place, ty)) = self.place(ctx, target) else {
            return error_expr(span);
        };
        let Some(op) = op else {
            // (An element `[A, ...T[]]` always has: of its own type.)
            let fixed = match (&place, &target.kind) {
                (Place::Elem { array, .. }, ast::ExprKind::Index { index, .. }) => {
                    super::member::fixed_elem_at(array.ty, index)
                }
                _ => None,
            };
            let v = self.check_expr_for(ctx, value, fixed.unwrap_or(ty));
            let v = match fixed {
                Some(own) => self.coerce_value(ctx, v, own),
                None => v,
            };
            let vt = v.ty;
            let value = self.coerce_value(ctx, v, ty);
            let key = match &place {
                Place::Local(l) => Some(NKey::Local(*l)),
                Place::Global(g) if matches!(target.kind, ast::ExprKind::Ident(_)) => {
                    Some(NKey::Global(*g))
                }
                // (A captured variable: read checked when boxed, see
                // `read_capture`.)
                Place::Capture(i) | Place::CaptureBox(i) => Some(NKey::Capture(*i)),
                // `this.p = v` narrows `this.p` (as `this.p !== undefined`
                // does).
                // (Reads check it, as other code may change it, also while
                // a generator or async function is suspended. The object of
                // a generator itself changes then.)
                // (`C.p = v` of a static field does so too.)
                Place::Field { .. } | Place::IfaceField { .. } | Place::Global(_)
                    if !crate::types::generator::is_state(target) =>
                {
                    self.path_of(ctx, target)
                        .map(|(k, _)| k)
                        .filter(|k| matches!(k, NKey::Field(..)))
                }
                _ => None,
            };
            let slot = match &place {
                Place::Local(l) => Some(evolve::Slot::Local(*l)),
                Place::Global(g) => Some(evolve::Slot::Global(*g)),
                _ => None,
            };
            if let Some(slot) = slot {
                ctx.narrow.remove(&NKey::Unassigned(slot));
            }
            // (A local closures assign is only assumed to stay as it is:
            // any call may change it.)
            let closure_assigned = matches!(&place, Place::Local(_))
                && matches!(&target.kind, ast::ExprKind::Ident(id) if ctx.assigned.by_closure(&id.name));
            let given = ctx.given.clone();
            self.forget_target(ctx, target);
            let mut narrowed = None;
            if let Some(key) = key {
                ctx.narrow.remove(&key);
                if let Some(n) = self.declared_narrowing(vt, ty) {
                    ctx.given = given;
                    ctx.given.add(key.clone(), Some(n));
                    match (closure_assigned, &place) {
                        (true, Place::Local(l)) => ctx.narrow.insert(NKey::Assumed(*l), n),
                        _ => ctx.narrow.insert(key, n),
                    };
                    narrowed = Some(n);
                }
            }
            let assign = mk(
                ExprKind::Assign {
                    place,
                    value: Box::new(value),
                },
                ty,
                span,
            );
            // (Its value has the assigned value's type, as in TypeScript:
            // `m.set(k, (v = { ... }))` with `v: V | undefined`.)
            return match narrowed {
                Some(n) => self.narrow_expr(assign, n),
                None => assign,
            };
        };
        if ty == Ty::Error {
            self.check_expr(ctx, value, None);
            return error_expr(span);
        }
        // `x op= v`, read at its narrowed type as in TypeScript: `x = x op
        // v`.
        if self.reads_narrowed(ctx, target, ty) {
            let next = binary(op, target, value, span);
            return self.assign(ctx, None, target, &next, span);
        }
        self.forget_target(ctx, target);
        // `b op= v` with `b` of a class implementing `op`.
        if crate::types::operator::binary_key(op).is_some_and(|k| self.class_op(ty, k, 1).is_some())
        {
            return self.operator_compound(ctx, place, ty, op, value, span);
        }
        let (op, value) = if op == ast::BinaryOp::Add && ty == Ty::Str {
            let v = self.check_expr(ctx, value, None);
            let v = self.added(v);
            (hir::CompoundOp::Concat, self.stringify(ctx, v))
        } else {
            let ok = if op.is_bitwise() {
                ty.is_integer() || ty == Ty::F64
            } else if op == ast::BinaryOp::Exp {
                ty.is_float()
            } else {
                ty.is_numeric() && !op.is_comparison()
            };
            if !ok {
                self.bad_operands(op, ty, ty, span);
                return error_expr(span);
            }
            let v = self.check_expr_coerce(ctx, value, ty);
            (hir::CompoundOp::Arith(bin_op(op)), v)
        };
        mk(
            ExprKind::CompoundAssign {
                place,
                op,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// `u.p = v` and `u.p op= v` where `u` is of one of several object
    /// types (see [`Self::union_target`]).
    fn union_assign(
        &mut self,
        ctx: &mut FnCtx,
        op: Option<ast::AssignOp>,
        target: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> Option<hir::Expr> {
        let mut stmts = Vec::new();
        let (place, _) = self.union_target(ctx, target, &mut stmts)?;
        let value = self.assign(ctx, op, &place, value, span);
        self.property_written(ctx, target, value.ty);
        let ty = value.ty;
        Some(seq(stmts, value, ty, span))
    }

    /// `delete o.p`, `p` an optional property of an object type or class
    /// (or of each member of a union of them): of the object at run time,
    /// which then does not have the property.
    pub(super) fn delete_property(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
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
        let of = self.object_ty(ctx, object)?;
        for m in of.members() {
            let ty = self.written_property(ctx, m, property)?;
            if !(ty == Ty::Error || ty.has_member(Ty::Undefined)) {
                return None;
            }
        }
        let object = self.check_expr(ctx, object, None);
        self.forget_target(ctx, target);
        if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, target) {
            ctx.narrow.insert(key, Ty::Undefined);
        }
        let args = vec![object, Self::str_const(&property.name, property.span)];
        Some(self.intrinsic(hir::Intrinsic::AnyDelete, args, Ty::Bool, span))
    }

    /// Property `target` got a value of type `value`, which it now has, as
    /// in TypeScript.
    fn property_written(&mut self, ctx: &mut FnCtx, target: &ast::Expr, value: Ty) {
        let given = ctx.given.clone();
        self.forget_target(ctx, target);
        if let Some((key @ NKey::Field(..), declared)) = self.path_of(ctx, target) {
            if value != declared && !value.is_dynamic() && self.extends_ty(value, declared) {
                ctx.given = given;
                ctx.given.add(key.clone(), Some(value));
                ctx.narrow.insert(key, value);
            }
        }
    }

    /// Drops what is known of `target`, which is written: of a property,
    /// through whatever name; of a variable's properties.
    pub(crate) fn forget_target(&mut self, ctx: &mut FnCtx, target: &ast::Expr) {
        if let Some((key, _)) = self.path_of(ctx, target) {
            ctx.given.add(key, None);
        }
        match &target.kind {
            ast::ExprKind::Member { property, .. } => self.forget_field(ctx, &property.name),
            ast::ExprKind::Index { index, .. } => {
                self.forget_elements(ctx);
                if let Some(name) = self.static_prop_key(ctx, index) {
                    self.forget_field(ctx, &name);
                }
            }
            ast::ExprKind::Ident(id) => match self.path_of(ctx, target) {
                Some((NKey::Local(l), _)) => self.forget_local(ctx, l),
                Some((NKey::Global(g), _)) => self.forget_global(ctx, g),
                Some((NKey::Field(..), _)) => self.forget_field(ctx, &id.name),
                _ => {}
            },
            _ => {}
        }
    }

    /// `target` when it is a property of a value of a union of object types
    /// and classes that all have it: the property of the value (moved to
    /// `stmts`) as an object with only that property, of the type values
    /// written to it must have, that of each member of the union; with the
    /// type it is read as.
    fn union_target(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        stmts: &mut Vec<hir::Stmt>,
    ) -> Option<(ast::Expr, Ty)> {
        let ast::ExprKind::Member {
            object,
            property,
            optional: false,
        } = &target.kind
        else {
            return None;
        };
        let of = self.object_ty(ctx, object).filter(|t| t.is_union())?;
        let types: Vec<Ty> = (of.members().into_iter())
            .map(|m| self.written_property(ctx, m, property))
            .collect::<Option<_>>()?;
        let declared = Ty::union(types.iter().copied());
        let fits = |m: &Ty| {
            let within = |t: &Ty| t.members().iter().any(|n| m == n || m.lit_within(*n));
            types.iter().all(within)
        };
        let written = Ty::union(declared.members().into_iter().filter(fits));
        if written == Ty::Never {
            return None;
        }
        let view = Ty::object(vec![(property.name.clone(), written)]);
        let mut value = self.check_expr(ctx, object, None);
        if self.retypes_to(value.ty, view) {
            value = self.coerce(value, view);
        } else {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!(
                    "property `{}` of `{}` is written by name at run time",
                    property.name, value.ty
                ),
                target.span,
                "narrow the value first (`in`, a discriminant)",
            );
            self.open_ifaces_of(&[view]);
            value.ty = view;
        }
        let object = Box::new(self.bind_temp(ctx, value, stmts));
        let place = ast::ExprKind::Member {
            object,
            property: property.clone(),
            optional: false,
        };
        Some((e(place, target.span), declared))
    }

    /// The type of property `property` of objects of type `of` when it can be
    /// written (one that cannot is reported).
    fn written_property(&mut self, ctx: &FnCtx, of: Ty, property: &ast::Ident) -> Option<Ty> {
        let (ty, readonly) = if let Some(class) = self.class_index(of) {
            let setter = setter(&property.name);
            match self.classes[class].field(&property.name) {
                Some((_, f)) => {
                    let (ty, readonly, access, owner) = (f.ty, f.readonly, f.access, f.owner);
                    self.check_access(ctx, access, owner, &property.name, property.span);
                    (ty, readonly)
                }
                None => {
                    let set = self.classes[class].method(&setter)?.func;
                    (*self.funcs[set.0 as usize].params.last()?, false)
                }
            }
        } else if of.is_structural() && of.elem().is_none() && of.dict_value().is_none() {
            let members = self.members_of(of)?;
            let setter = setter(&property.name);
            match members.fields.iter().find(|f| f.0 == property.name) {
                Some(f) => (f.1, f.2),
                None => {
                    let set = members.methods.iter().find(|m| m.0 == setter)?;
                    (*set.1.first()?, false)
                }
            }
        } else {
            return None;
        };
        if readonly {
            self.readonly(property);
        }
        Some(ty)
    }

    /// `target`, to be read and then written, with what must run only once
    /// for it moved to `stmts`: its object, unless a path names it, and its
    /// key. `None` when there is nothing to move.
    fn once(
        &mut self,
        ctx: &mut FnCtx,
        target: &ast::Expr,
        stmts: &mut Vec<hir::Stmt>,
    ) -> Option<ast::Expr> {
        use ast::ExprKind as E;
        fn no_effects(key: &ast::Expr) -> bool {
            match &key.kind {
                E::Ident(_) | E::This | E::Super | E::Str(_) | E::Number { .. } => true,
                E::Unary { expr, .. } | E::NonNull(expr) | E::As { expr, .. } => no_effects(expr),
                E::Binary { lhs, rhs, .. } => no_effects(lhs) && no_effects(rhs),
                E::Template { exprs, .. } => exprs.iter().all(no_effects),
                _ => false,
            }
        }
        let (object, key) = match &target.kind {
            E::Member {
                object,
                optional: false,
                ..
            } => (object, None),
            E::Index {
                object,
                index,
                optional: false,
            } => (object, Some(index)),
            _ => return None,
        };
        let key_once = key.is_some_and(|k| !no_effects(k));
        let object_once = match (&object.kind, self.path_of(ctx, object)) {
            (E::This | E::Super, _) => false,
            // (A name that is no variable: a class.)
            (E::Ident(_), path) => key_once && path.is_some(),
            (_, path) => key_once || path.is_none(),
        };
        if !key_once && !object_once {
            return None;
        }
        let mut target = target.clone();
        let (E::Member { object, .. } | E::Index { object, .. }) = &mut target.kind else {
            unreachable!()
        };
        if object_once {
            let value = self.check_expr(ctx, object, None);
            **object = self.bind_temp(ctx, value, stmts);
        }
        if let E::Index { index, .. } = &mut target.kind {
            if key_once {
                let value = self.check_expr(ctx, index, None);
                **index = self.bind_temp(ctx, value, stmts);
            }
        }
        Some(target)
    }

    /// The type of the object of an assignment's target, when it is a value.
    pub(super) fn object_ty(&mut self, ctx: &mut FnCtx, object: &ast::Expr) -> Option<Ty> {
        if let Some((_, t)) = self.path_of(ctx, object) {
            return Some(t);
        }
        let is_value = match &object.kind {
            // (`this`, a class or a namespace, and a member of one.)
            ast::ExprKind::Ident(_) | ast::ExprKind::This | ast::ExprKind::Super => false,
            ast::ExprKind::Member { object, .. } => self.object_ty(ctx, object).is_some(),
            _ => true,
        };
        is_value.then(|| self.speculate(|c| c.check_expr(ctx, object, None).ty).0)
    }

    /// Whether `target`, whose object is a path, is an entry of a dictionary
    /// (`d.k`, `d[k]`): `d[k] += v` is `d[k] = d[k] + v`.
    fn is_dict_entry(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> bool {
        let (ast::ExprKind::Member {
            object,
            optional: false,
            ..
        }
        | ast::ExprKind::Index {
            object,
            optional: false,
            ..
        }) = &target.kind
        else {
            return false;
        };
        (self.path_of(ctx, object)).is_some_and(|(_, t)| t.dict_value().is_some())
            || self.is_index_entry(ctx, target)
    }

    /// Assignable member: an instance field or a static field.
    pub(crate) fn member_place(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<(Place, Ty)> {
        if let ast::ExprKind::Ident(id) = &object.kind {
            if let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) {
                return match self.classes[c].statics.get(&property.name).copied() {
                    Some(StaticMember::Field {
                        global,
                        readonly,
                        access,
                        owner,
                    }) => {
                        self.check_access(ctx, access, owner, &property.name, property.span);
                        if readonly {
                            self.readonly(property);
                            return None;
                        }
                        let ty = self.globals[global.0 as usize]
                            .ty
                            .unwrap_or_else(|| self.static_field_ty(c, &property.name, global));
                        Some((Place::Global(global), ty))
                    }
                    _ => {
                        self.error(
                            codes::INVALID_TARGET,
                            format!("`{}.{}` is not an assignable field", id.name, property.name),
                            span,
                        );
                        None
                    }
                };
            }
        }
        let obj = self.check_expr(ctx, object, None);
        if obj.ty == Ty::Error {
            return None;
        }
        if obj.ty.is_structural() {
            return self.iface_field_place(obj, property).flatten();
        }
        let Some(class) = self.class_index(obj.ty) else {
            self.error(
                codes::INVALID_TARGET,
                format!("cannot assign to a property of `{}`", obj.ty),
                span,
            );
            return None;
        };
        let Some((fi, f)) = self.classes[class].field(&property.name) else {
            self.error(
                codes::NO_PROPERTY,
                format!("type `{}` has no field `{}`", obj.ty, property.name),
                property.span,
            );
            return None;
        };
        let (ty, readonly, access, owner) = (f.ty, f.readonly, f.access, f.owner);
        let set_by = f.set_by;
        self.check_access(ctx, access, owner, &property.name, property.span);
        if readonly {
            // Readonly fields may only be assigned through `this` in a
            // constructor of the declaring class.
            let in_own_ctor = ctx.in_ctor && ctx.this_class == Some(set_by);
            if !(in_own_ctor && matches!(object.kind, ast::ExprKind::This)) {
                self.readonly(property);
                return None;
            }
        }
        Some((
            Place::Field {
                object: Box::new(obj),
                class: hir::ClassId(class as u32),
                field: fi as u32,
            },
            ty,
        ))
    }

    pub(crate) fn readonly(&mut self, property: &ast::Ident) {
        self.error(
            codes::ASSIGN_CONST,
            format!(
                "cannot assign to `{}` because it is read-only",
                property.name
            ),
            property.span,
        );
    }
}
