//! Assignments, plain and compound, and the places they write.

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Lit, Place, Ty};
use tsl_syntax::ast;

use super::ops::bin_op;
use crate::{
    accessor::Write,
    class::StaticMember,
    destructure::e,
    hir_build::{error_expr, mk, seq},
    narrow::NKey,
    Binding, Checker, FnCtx,
};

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
        if !crate::defaults::simple_operand(object) || !crate::defaults::simple_operand(index) {
            return None;
        }
        let (ot, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
        if !(ot.is_structural() || self.class_index(ot).is_some())
            || ot.elem().is_some()
            || ot.dict_value().is_some()
            || crate::typeops::tuple_elems(ot).is_some()
        {
            return None;
        }
        let it = self.key_literal_type(ctx, index);
        let (base, values) = it.literals()?;
        if base != Ty::Str || values.len() < 2 {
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
        if tys.iter().any(|x| *x != t) {
            return None;
        }
        let mut stmts = Vec::new();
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
        let mut chain = store(last);
        for key in rest.iter().rev() {
            chain = ex(ast::ExprKind::Cond {
                cond: Box::new(ex(ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(k.clone()),
                    rhs: Box::new(ex(ast::ExprKind::Str(key.clone()))),
                })),
                then: Box::new(store(key)),
                else_: Box::new(chain),
            });
        }
        let value = self.check_expr(ctx, &chain, None);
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
        use crate::prelude::PreludeFn;
        if matches!(write, Write::Assign(None, _)) {
            return None;
        }
        let mut stmts = Vec::new();
        let is_any = |c: &mut Self, ctx: &mut FnCtx, x: &ast::Expr| {
            c.path_of(ctx, x).is_some_and(|(_, t)| t == Ty::Any)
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
        if let Some(t) = self.ns_rewrite(ctx, target) {
            return self.update(ctx, &t, increment, prefix, span);
        }
        if let ast::ExprKind::Ident(id) = &target.kind {
            if self.resolve_name(ctx, &id.name).is_none() {
                if let Some((get_f, set_f, elem_ty)) = self.captured_by_class_mut(ctx, &id.name) {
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
                                    object: Box::new(e(ast::ExprKind::This, span)),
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
                                    object: Box::new(e(ast::ExprKind::This, span)),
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
        if let Some(target) = self.once(ctx, target, &mut stmts) {
            let value = self.update(ctx, &target, increment, prefix, span);
            let ty = value.ty;
            return seq(stmts, value, ty, span);
        }
        if self.is_dict_entry(ctx, target) {
            // `d[k]++`: `d[k] = d[k] + 1`.
            let cur = self.check_expr(ctx, target, None);
            let ty = cur.ty;
            if !ty.is_numeric() {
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
            let next = e(
                ast::ExprKind::Binary {
                    op: if increment {
                        ast::BinaryOp::Add
                    } else {
                        ast::BinaryOp::Sub
                    },
                    lhs: Box::new(old.clone()),
                    rhs: Box::new(e(
                        ast::ExprKind::Number {
                            value: 1.0,
                            is_int: true,
                        },
                        span,
                    )),
                },
                span,
            );
            let next = self.check_expr_coerce(ctx, &next, ty);
            let next = self.bind_temp(ctx, next, &mut stmts);
            let set = self.assign(ctx, None, target, &next, span);
            stmts.push(hir::Stmt::Expr(set));
            let res = self.check_expr(ctx, if prefix { &next } else { &old }, None);
            return seq(stmts, res, ty, span);
        }
        let write = Write::Update { increment, prefix };
        if let Some(e) = self.any_compound(ctx, target, write, span) {
            return e;
        }
        if let Some(e) = self.index_op_write(ctx, target, write, span) {
            return e;
        }
        if let Some(e) = self.accessor_write(ctx, target, write, span) {
            return e;
        }
        let Some((place, ty)) = self.place(ctx, target) else {
            return error_expr(span);
        };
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
                        let place = self.member_place(ctx, object, &prop, target.span);
                        self.forget_field(ctx, &prop.name);
                        return place;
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
                    let place = self.member_place(ctx, object, &prop, target.span);
                    self.forget_field(ctx, &prop.name);
                    return place;
                }
            }
            let idx = self.check_index(ctx, index);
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
            let place = self.member_place(ctx, object, property, target.span);
            self.forget_field(ctx, &property.name);
            return place;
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
                let declared = self.globals[global.0 as usize].ty.unwrap_or(Ty::Error);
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

    pub(crate) fn assign(
        &mut self,
        ctx: &mut FnCtx,
        op: Option<ast::AssignOp>,
        target: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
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
        let op = match op {
            Some(ast::AssignOp::Logical(op)) => {
                let value = e(
                    ast::ExprKind::Logical {
                        op,
                        lhs: Box::new(target.clone()),
                        rhs: Box::new(value.clone()),
                    },
                    span,
                );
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
        // Mutably captured variable inside a local class (`x = v` / `x += v`).
        if let ast::ExprKind::Ident(id) = &target.kind {
            if self.resolve_name(ctx, &id.name).is_none() {
                if let Some((get_f, set_f, elem_ty)) = self.captured_by_class_mut(ctx, &id.name) {
                    let rhs_ast = match op {
                        Some(bop) => {
                            let get_call = e(
                                ast::ExprKind::Call {
                                    optional: false,
                                    callee: Box::new(e(
                                        ast::ExprKind::Member {
                                            object: Box::new(e(ast::ExprKind::This, span)),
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
                                    object: Box::new(e(ast::ExprKind::This, span)),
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
            let next = e(
                ast::ExprKind::Binary {
                    op,
                    lhs: Box::new(target.clone()),
                    rhs: Box::new(value.clone()),
                },
                span,
            );
            return self.assign(ctx, None, target, &next, span);
        }
        if let Some(e) = self.any_compound(ctx, target, Write::Assign(op, value), span) {
            return e;
        }
        if let Some(e) = self.index_op_write(ctx, target, Write::Assign(op, value), span) {
            return e;
        }
        if let Some(e) = self.accessor_write(ctx, target, Write::Assign(op, value), span) {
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
                    return mk(
                        ExprKind::DictSet {
                            dict: Box::new(dict),
                            key: Box::new(key),
                            value: Box::new(value),
                        },
                        v,
                        span,
                    );
                }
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
                        Err(p) => Self::str_const(&p.name, p.span),
                        Ok(i) => self.check_expr(ctx, i, None),
                    };
                    let value = self.check_expr(ctx, value, None);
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
                    let c = self.class_index(base)?;
                    if self.classes[c].field(&property.name).is_some() {
                        return None;
                    }
                    props
                        .iter()
                        .find(|(n, _)| *n == property.name)
                        .map(|(_, pt)| (base, *pt))
                });
                if let Some((base, pt)) = ext {
                    let obj = self.check_expr(ctx, object, None);
                    let value = self.check_expr_for(ctx, value, pt);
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
            let v = self.check_expr_for(ctx, value, ty);
            let vt = v.ty;
            let value = self.coerce_value(ctx, v, ty);
            let key = match &place {
                Place::Local(l) => Some(NKey::Local(*l)),
                Place::Global(g) => Some(NKey::Global(*g)),
                // (A captured variable: read checked when boxed, see
                // `read_capture`.)
                Place::Capture(i) | Place::CaptureBox(i) => Some(NKey::Capture(*i)),
                // `this.p = v` narrows `this.p` (as `this.p !== undefined`
                // does).
                // (Not in the steps of a generator or async function: its
                // fields change while it is suspended.)
                Place::Field { .. } | Place::IfaceField { .. } if ctx.resumable.is_none() => self
                    .path_of(ctx, target)
                    .map(|(k, _)| k)
                    .filter(|k| matches!(k, NKey::Field(..))),
                _ => None,
            };
            if let Place::Local(l) = &place {
                ctx.narrow.remove(&NKey::Unassigned(*l));
            }
            // (A local closures assign keeps no narrowing from an
            // assignment: any call may change it.)
            let closure_assigned = matches!(&place, Place::Local(_))
                && matches!(&target.kind, ast::ExprKind::Ident(id) if ctx.closure_assigned.contains(&id.name));
            let mut narrowed = None;
            if let Some(key) = key {
                ctx.narrow.remove(&key);
                if let Some(n) = self
                    .declared_narrowing(vt, ty)
                    .filter(|_| !closure_assigned)
                {
                    ctx.narrow.insert(key, n);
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
        // `x op= v` on a variable narrowed from a nullable declared type
        // (`let x: number | null`, after `x != null`): `x = x op v`, read
        // at its narrowed type as in TypeScript.
        if matches!(&target.kind, ast::ExprKind::Ident(_))
            && ty.is_nullable()
            && self
                .path_of(ctx, target)
                .is_some_and(|(_, t)| t != ty && !t.is_nullable())
        {
            let next = e(
                ast::ExprKind::Binary {
                    op,
                    lhs: Box::new(target.clone()),
                    rhs: Box::new(value.clone()),
                },
                span,
            );
            return self.assign(ctx, None, target, &next, span);
        }
        // `b op= v` with `b` of a class implementing `op`.
        if crate::operator::binary_key(op).is_some_and(|k| self.class_op(ty, k, 1).is_some()) {
            return self.operator_compound(ctx, place, ty, op, value, span);
        }
        let (op, value) = if op == ast::BinaryOp::Add && ty == Ty::Str {
            let v = self.check_expr(ctx, value, None);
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
                E::Ident(_) | E::This | E::Str(_) | E::Number { .. } => true,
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
            (E::This, _) => false,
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
    fn object_ty(&mut self, ctx: &mut FnCtx, object: &ast::Expr) -> Option<Ty> {
        if let Some((_, t)) = self.path_of(ctx, object) {
            return Some(t);
        }
        let is_value = match &object.kind {
            // (`this`, a class or a namespace, and a member of one.)
            ast::ExprKind::Ident(_) | ast::ExprKind::This => false,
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
        self.check_access(ctx, access, owner, &property.name, property.span);
        if readonly {
            // Readonly fields may only be assigned through `this` in a
            // constructor of the declaring class.
            let in_own_ctor = ctx.in_ctor && ctx.this_class == Some(owner);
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
