//! Calls and `new`.

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir as hir;
use tsl_hir::{CmpOp, Const, ExprKind, Place, Ty};
use tsl_syntax::ast;

use super::{deref, ops::str_literal_as_string};
use crate::{
    class::StaticMember,
    hir_build::{error_expr, mk, seq},
    narrow::NKey,
    overriding::MethodRef,
    Binding, Checker, FnCtx,
};

/// Whether array method `name` changes the array.
pub(crate) fn is_array_mutator(name: &str) -> bool {
    matches!(
        name,
        "push"
            | "pop"
            | "shift"
            | "unshift"
            | "splice"
            | "sort"
            | "reverse"
            | "fill"
            | "copyWithin"
    )
}

impl Checker<'_> {
    /// Checks the arguments of a call that has an error, for theirs.
    pub(crate) fn check_args_only(&mut self, ctx: &mut FnCtx, args: &[ast::Expr]) {
        for a in args {
            self.check_expr(ctx, a, None);
        }
    }

    /// A call that has an error, which was reported: only its arguments are
    /// checked.
    pub(crate) fn failed_call(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        self.check_args_only(ctx, args);
        error_expr(span)
    }

    /// Checks `new C<T>(args)`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_new(
        &mut self,
        ctx: &mut FnCtx,
        class: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        if class.name == "Array"
            && matches!(
                self.lookup(ctx, "Array"),
                None | Some(Binding::Namespace(_))
            )
        {
            return self.new_array(ctx, type_args, args, expected, span);
        }
        let new = self.new_object(ctx, class, type_args, args, expected, span);
        self.stage_captures(ctx, new)
    }

    /// The arguments of a call through `any`, each as it is (spread
    /// arguments are not supported).
    pub(crate) fn any_args(&mut self, ctx: &mut FnCtx, args: &[ast::Expr]) -> Vec<hir::Expr> {
        args.iter()
            .map(|a| {
                if let ast::ExprKind::Spread(_) = &a.kind {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        "spread arguments in a call through `any` are not supported",
                        a.span,
                    );
                }
                self.check_expr(ctx, a, None)
            })
            .collect()
    }

    /// Reports a call of a value that is not a function (a dynamic value;
    /// the arguments are still checked).
    pub(crate) fn report_uncallable(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        self.check_args_only(ctx, args);
        if callee.ty != Ty::Error {
            self.diags.push(
                Diagnostic::error(
                    codes::NOT_CALLABLE,
                    format!("a value of type `{}` cannot be called", callee.ty),
                )
                .with_span(callee.span)
                .with_help("narrow the value first, e.g. with `instanceof`"),
            );
        }
        error_expr(span)
    }

    fn method_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if matches!(object.kind, ast::ExprKind::Super) {
            return self.super_method_call(ctx, method, type_args, args, span);
        }
        if let ast::ExprKind::Ident(id) = &object.kind {
            if let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) {
                return self.static_call(ctx, c, method, type_args, args, span);
            }
        }
        let obj = self.check_expr(ctx, object, None);
        self.method_call_on(ctx, obj, method, type_args, args, span)
    }

    /// An array method on a tuple (a fixed-length struct): the methods
    /// that do not modify the receiver run on an array of its elements
    /// (`[#t[0], .., #t[n-1]].m(args)`, the same result as in JS); those
    /// that modify it are errors.
    #[allow(clippy::too_many_arguments)]
    fn tuple_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        len: usize,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let name = method.name.as_str();
        if is_array_mutator(name) {
            let ty = obj.ty;
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "`{name}` would change tuple `{ty}`, which has a fixed length and layout"
                    ),
                )
                .with_span(method.span)
                .with_help(format!("copy it into an array first: `[...t].{name}(...)`")),
            );
            return self.failed_call(ctx, args, span);
        }
        // A tuple stored as an array: read as an array of the union of its
        // elements (literal types kept: `(["a", "b"] as const).map(...)`).
        if let Some(arr) = obj.ty.tuple_array() {
            let mut obj = obj;
            obj.ty = Ty::readonly_array(arr.elem().expect("array type"));
            return self.method_call_on(ctx, obj, method, type_args, args, span);
        }
        let elem_union = Ty::union(obj.ty.tuple_fields().unwrap_or_default());
        let span0 = obj.span;
        let mut stmts = Vec::new();
        let t = self.bind_temp(ctx, obj, &mut stmts);
        let ex = |kind| ast::Expr { kind, span: span0 };
        let items = (0..len)
            .map(|i| {
                ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(crate::destructure::number(i, span0)),
                    optional: false,
                })
            })
            .collect();
        let expected = (elem_union != Ty::Never).then(|| Ty::array(elem_union));
        let array = self.check_expr(ctx, &ex(ast::ExprKind::Array(items)), expected);
        let value = self.method_call_on(ctx, array, method, type_args, args, span);
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// `array.pop()`: the last element, or `undefined` when the array is
    /// empty (`(#a = array, #a.length > 0 ? #a.pop() : undefined)`).
    fn optional_pop(&mut self, ctx: &mut FnCtx, array: hir::Expr, span: Span) -> hir::Expr {
        let elem = array.ty.elem().expect("array type");
        let ty = Ty::union([elem, Ty::Undefined]);
        let mut stmts = Vec::new();
        let a = self.temp(ctx, array, &mut stmts);
        let len = mk(ExprKind::ArrayLen(Box::new(a.clone())), Ty::I32, span);
        let nonempty = mk(
            ExprKind::Compare {
                op: CmpOp::Gt,
                lhs: Box::new(len),
                rhs: Box::new(mk(ExprKind::Const(Const::I32(0)), Ty::I32, span)),
            },
            Ty::Bool,
            span,
        );
        let last = mk(ExprKind::ArrayPop(Box::new(a)), elem, span);
        let last = self.coerce(last, ty);
        let value = mk(
            ExprKind::Cond {
                cond: Box::new(nonempty),
                then: Box::new(last),
                else_: Box::new(mk(ExprKind::Const(Const::Undefined), ty, span)),
            },
            ty,
            span,
        );
        seq(stmts, value, ty, span)
    }

    /// `object.pop()` under `!`: on an array, the last element without
    /// boxing (an empty array is a `TypeError`, as `!` on `undefined`);
    /// otherwise the ordinary method call, as `Err`. `None` when `e` is not
    /// such a call (nothing is checked then).
    pub(super) fn pop_non_null(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
    ) -> Option<Result<hir::Expr, hir::Expr>> {
        let ast::ExprKind::Call {
            callee,
            type_args,
            args,
            optional: false,
        } = &e.kind
        else {
            return None;
        };
        let ast::ExprKind::Member {
            object,
            property,
            optional: false,
        } = &callee.kind
        else {
            return None;
        };
        if property.name != "pop" || !args.is_empty() || !type_args.is_empty() {
            return None;
        }
        // `super.pop()` and static methods are resolved by name.
        let by_name = match &object.kind {
            ast::ExprKind::Super => true,
            ast::ExprKind::Ident(id) => !matches!(
                self.lookup(ctx, &id.name),
                Some(Binding::Local { .. } | Binding::Global { .. })
            ),
            _ => false,
        };
        if by_name {
            return None;
        }
        let obj = self.check_expr(ctx, object, None);
        Some(match obj.ty.elem() {
            Some(elem) if !obj.ty.is_readonly_array() => {
                Ok(mk(ExprKind::ArrayPop(Box::new(obj)), elem, e.span))
            }
            _ => Err(self.method_call_on(ctx, obj, property, &[], &[], e.span)),
        })
    }

    /// `x.m(args)` on an `any` value where strings or arrays (of `any`)
    /// have a method `m` (the call checks on them): a test of what the
    /// value is at run time, calling
    /// the method of the one it is (checked as a call on that type), and
    /// the method looked up by name otherwise.
    fn any_builtin_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        // (Those whose call checks: a method of theirs, the prelude's or
        // built in, `push`.)
        let candidates = [
            (Ty::Str, hir::TypeTest::Str),
            (Ty::array(Ty::Any), hir::TypeTest::Array),
        ];
        self.temps += 1;
        let local = ctx.add_local(&format!("#tmp{}", self.temps), Ty::Any);
        let load = mk(ExprKind::Load(Place::Local(local)), Ty::Any, span);
        let mut branches = Vec::new();
        for (t, mut test) in candidates {
            // (A method changing an array works on the array itself, so on
            // one of references only, as `any[]` is: one of numbers would
            // be converted into a copy. Others read a copy as well.)
            if t.elem().is_some() && is_array_mutator(&method.name) {
                test = hir::TypeTest::RefArray;
            }
            let recv = self.narrow_checked(load.clone(), t);
            let (call, d) =
                self.speculate(|c| c.method_call_on(ctx, recv, method, type_args, args, span));
            if d.has_errors() {
                continue;
            }
            self.diags.extend(d);
            let value = if call.ty == Ty::Void {
                seq(
                    vec![hir::Stmt::Expr(call)],
                    mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span),
                    Ty::Undefined,
                    span,
                )
            } else {
                call
            };
            let value = self.coerce(value, Ty::Any);
            branches.push((test, value));
        }
        if branches.is_empty() {
            return Err(obj);
        }
        self.perf(
            codes::PERF_ANY_CALL,
            format!(
                "method `{}` of an `any` value chosen at run time",
                method.name
            ),
            span,
            "give the value a type",
        );
        let mut all = vec![load.clone(), Self::str_const(&method.name, method.span)];
        all.extend(self.any_args(ctx, args));
        let mut result = self.any_prim(hir::InstPrim::ReflectCall, all, span);
        for (test, value) in branches.into_iter().rev() {
            let cond = mk(
                ExprKind::TypeTest {
                    expr: Box::new(load.clone()),
                    test,
                },
                Ty::Bool,
                span,
            );
            result = mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(value),
                    else_: Box::new(result),
                },
                Ty::Any,
                span,
            );
        }
        Ok(seq(
            vec![hir::Stmt::Let { local, init: obj }],
            result,
            Ty::Any,
            span,
        ))
    }

    /// `obj.method(args)` for a checked receiver.
    pub(crate) fn method_call_on(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let obj = str_literal_as_string(obj);
        // A method of `never` (unreachable code): its arguments are checked,
        // the result is `never`.
        if obj.ty == Ty::Never {
            let stmts = args
                .iter()
                .map(|a| hir::Stmt::Expr(self.check_expr(ctx, a, None)))
                .collect();
            return seq(stmts, obj, Ty::Never, span);
        }
        if let Some(elems) = crate::typeops::tuple_elems(obj.ty) {
            if !elems.is_empty() {
                return self.tuple_method(ctx, obj, elems.len(), method, type_args, args, span);
            }
        }
        let obj = match self.generic_class_method_call(ctx, obj, method, type_args, args, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        // (A generic method of the standard library's: see `proto_call`.)
        let proto_generic = crate::proto::proto_class(obj.ty).is_some_and(|c| {
            self.proto_methods
                .get(&(c.to_string(), method.name.clone()))
                .is_some_and(|f| !self.funcs[f.0 as usize].type_params.is_empty())
        });
        if let Some(t) = type_args
            .first()
            .filter(|_| !obj.ty.is_structural() && !proto_generic)
        {
            self.error(codes::TYPE_MISMATCH, "this method is not generic", t.span());
        }
        if obj.ty == Ty::Error {
            self.error_args += 1;
            self.check_args_only(ctx, args);
            self.error_args -= 1;
            return error_expr(span);
        }
        if obj.ty == Ty::Any {
            // A method strings or arrays have: called as theirs when the
            // value is one at run time (their methods are the prelude's
            // functions, not looked up by name).
            let obj = match self.any_builtin_method_call(ctx, obj, method, type_args, args, span) {
                Ok(e) => return e,
                Err(obj) => obj,
            };
            // `x.m(args)` on an `any` value: the method found at run time
            // (P2002).
            self.perf(
                codes::PERF_ANY_CALL,
                format!(
                    "method `{}` of an `any` value called at run time",
                    method.name
                ),
                span,
                "give the value a type",
            );
            let mut all = vec![obj, Self::str_const(&method.name, method.span)];
            all.extend(self.any_args(ctx, args));
            return self.any_prim(hir::InstPrim::ReflectCall, all, span);
        }
        if obj.ty.is_dynamic() {
            return self.report_uncallable(ctx, obj, args, span);
        }
        if obj.ty.is_nullable() {
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "the value may be `{}` (its type is `{}`)",
                        obj.ty.nullish_part(),
                        obj.ty
                    ),
                )
                .with_span(obj.span)
                .with_help("check it first, or use `?.` or `!`"),
            );
            return self.failed_call(ctx, args, span);
        }
        let obj = deref(obj, hir::Access::Read(method.name.clone()));
        if let Some(class) = self.class_index(obj.ty) {
            if self.is_template_strings_array(obj.ty)
                && self.classes[class].method(&method.name).is_none()
                && !is_array_mutator(&method.name)
            {
                let cooked = self.template_strings_as_array(obj.clone());
                if let Ok(e) = self.builtin_method(ctx, cooked, method, &[], args, span) {
                    return e;
                }
            }
            return self.instance_call(ctx, obj, class, method, args, span);
        }
        if let Some(class) = self.host_class_of(obj.ty) {
            return self.host_method_call(ctx, obj, class, method, args, span);
        }
        if obj.ty.is_structural() {
            if let Some(e) = self.iface_call(ctx, obj, method, type_args, args, span) {
                return e;
            }
            return error_expr(span);
        }
        // A union of arrays (or tuples stored as arrays) whose elements
        // have one representation (`["a", "b"] | ["c", "d"]`): read as an
        // array of the union of their elements.
        let mut obj = obj;
        if obj.ty.is_union() && !is_array_mutator(&method.name) {
            let elems: Option<Vec<Ty>> = obj
                .ty
                .members()
                .into_iter()
                .map(|m| m.elem().or_else(|| m.tuple_array().and_then(|a| a.elem())))
                .collect();
            if let Some(elems) = elems {
                let u = Ty::union(elems.iter().copied());
                if elems.iter().all(|&e| self.elem_repr_within(e, u)) {
                    obj.ty = Ty::readonly_array(u);
                }
            }
        }
        if obj.ty.is_readonly_array() && is_array_mutator(&method.name) {
            let (name, ty) = (&method.name, obj.ty);
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!("`{name}` would change `{ty}`, which is only read"),
                )
                .with_span(method.span)
                .with_help(format!("copy it into an array first: `[...a].{name}(...)`")),
            );
            return self.failed_call(ctx, args, span);
        }
        if let Some(elem) = obj.ty.elem() {
            match method.name.as_str() {
                // (Spread values go through its rest parameter.)
                "push"
                    if args
                        .iter()
                        .any(|a| matches!(a.kind, ast::ExprKind::Spread(_))) =>
                {
                    return self.push_spread(ctx, obj, elem, args, span);
                }
                "push" => {
                    let values = args
                        .iter()
                        .map(|a| self.check_expr_coerce(ctx, a, elem))
                        .collect();
                    return mk(
                        ExprKind::ArrayPush {
                            array: Box::new(obj),
                            values,
                        },
                        Ty::I32,
                        span,
                    );
                }
                "pop" => {
                    if !args.is_empty() {
                        self.error(codes::ARG_COUNT, "`pop` takes no arguments", span);
                    }
                    return self.optional_pop(ctx, obj, span);
                }
                _ => {}
            }
        }
        let obj = match self.builtin_method(ctx, obj, method, type_args, args, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        // A method of every class in a union: called on the object's
        // class. Arguments are evaluated once, before the dispatch (lambdas,
        // literals and names are checked again in each branch, for their
        // contextual types).
        self.union_method_call(ctx, obj, method, type_args, args, span)
    }

    /// Calls a generic method, or a method with generic overloads, of a class
    /// instance `obj`; gives `obj` back when the method is neither.
    fn generic_class_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        if let Some(class) = self.class_index(obj.ty) {
            if let Some(g) = self.classes[class]
                .generic_methods
                .iter()
                .find(|g| g.name == method.name && !g.is_static)
                .cloned()
            {
                return Ok(self.generic_method_call(ctx, obj, class, g, type_args, args, span));
            }
            if let Some(m) = self.classes[class].method(&method.name).cloned() {
                if self.generic_overloads.contains_key(&m.func) {
                    self.check_access(ctx, m.access, m.owner, &method.name, method.span);
                    return Ok(self.concrete_generic_overload_call(
                        ctx,
                        crate::overload::OverloadTarget::Instance {
                            obj,
                            class,
                            method: &m,
                        },
                        m.func,
                        &method.name,
                        type_args,
                        args,
                        span,
                    ));
                }
            }
        }
        Err(obj)
    }

    /// Calls `method` of a host class instance `obj`.
    fn host_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: u32,
        method: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let Some(m) = self.host_member(class, Some(&method.name)) else {
            self.error(
                codes::NO_PROPERTY,
                format!("`{}` has no method `{}`", obj.ty, method.name),
                method.span,
            );
            return self.failed_call(ctx, args, span);
        };
        let sig = self.hosts[m.0 as usize].clone();
        let rest = self.check_args(ctx, &method.name, &sig.params[1..], args, span);
        let mut all = vec![obj];
        all.extend(rest);
        mk(ExprKind::CallHost { host: m, args: all }, sig.ret, span)
    }

    /// Calls `method` on a union of classes, dispatching on the object's
    /// class (or reports that there is no such method).
    fn union_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if obj.ty.is_union()
            && obj
                .ty
                .members()
                .iter()
                .all(|m| self.class_index(*m).is_some())
        {
            let mut stmts = Vec::new();
            let (shared, diags) = self.speculate(|c| -> Vec<ast::Expr> {
                args.iter()
                    .map(|a| match &a.kind {
                        ast::ExprKind::Lambda(_)
                        | ast::ExprKind::Ident(_)
                        | ast::ExprKind::Number { .. }
                        | ast::ExprKind::Str(_)
                        | ast::ExprKind::Bool(_)
                        | ast::ExprKind::Null => a.clone(),
                        _ => {
                            let x = c.check_expr(ctx, a, None);
                            c.bind_temp(ctx, x, &mut stmts)
                        }
                    })
                    .collect()
            });
            if !diags.has_errors() {
                let r = self.union_class_dispatch(ctx, obj, span, |this, ctx, member| {
                    this.method_call_on(ctx, member, method, type_args, &shared, span)
                });
                match r {
                    Ok(value) => {
                        let ty = value.ty;
                        return seq(stmts, value, ty, span);
                    }
                    Err(o) => return self.no_method(ctx, o, method, args, span),
                }
            }
        }
        // A property of function type of each member (`t.body()` on a
        // union of `{ value: "A"; body: () => E } | ...`): read, then
        // called.
        if obj.ty.is_union() && type_args.is_empty() && !obj.ty.is_nullable() {
            let (read, diags) = self.speculate(|c| c.member_access(ctx, obj.clone(), method, span));
            if !diags.has_errors() && read.ty.signature().is_some() {
                return self.call_value(ctx, read, args, span);
            }
        }
        self.no_method(ctx, obj, method, args, span)
    }

    /// Reports a call of a method `obj` does not have.
    fn no_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let mut d = Diagnostic::error(
            codes::NO_PROPERTY,
            format!("type `{}` has no method `{}`", obj.ty, method.name),
        )
        .with_span(method.span);
        if obj.ty == Ty::Str || obj.ty.elem().is_some() {
            d = d.with_note("only the language built-ins are available; the standard library is planned for the next stage");
        }
        self.diags.push(d);
        self.failed_call(ctx, args, span)
    }

    /// `obj.x` / `obj.m(...)` on a union of classes that all have the
    /// member: a test of the object's class for each member (`instanceof`),
    /// each branch reading the member of that class (`access`); the result
    /// is the union of the branches' types. `Err(obj)` when `obj` is not
    /// such a union or a member does not have it.
    pub(crate) fn union_class_dispatch(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        span: Span,
        mut access: impl FnMut(&mut Self, &mut FnCtx, hir::Expr) -> hir::Expr,
    ) -> Result<hir::Expr, hir::Expr> {
        let mut members = obj.ty.members();
        if members.len() < 2 {
            return Err(obj);
        }
        // (One member may be an interface or object type: the last branch,
        // taken when the object is none of the classes; an instance of one
        // of them is read as such, which gives the same property.)
        let plain: Vec<Ty> = members
            .iter()
            .copied()
            .filter(|m| self.class_index(*m).is_none())
            .collect();
        match plain[..] {
            [] => {}
            [p] if p.is_structural() => {
                members.retain(|m| *m != p);
                members.push(p);
            }
            _ => return Err(obj),
        }
        let classes: Vec<usize> = members
            .iter()
            .map(|m| self.class_index(*m).unwrap_or(usize::MAX))
            .collect();
        let mut stmts = Vec::new();
        let ((u, branches), branch_diags) = self.speculate(|c| {
            let u = c.temp(ctx, obj.clone(), &mut stmts);
            let branches: Vec<hir::Expr> = members
                .iter()
                .map(|m| {
                    let narrowed = c.narrow_expr(u.clone(), *m);
                    access(c, ctx, narrowed)
                })
                .collect();
            (u, branches)
        });
        if branch_diags.has_errors() || branches.iter().any(|b| b.ty == Ty::Error) {
            return Err(obj);
        }
        self.diags.extend(branch_diags);
        let void = branches.iter().all(|b| b.ty == Ty::Void);
        let ty = if void {
            Ty::Void
        } else {
            Ty::union(branches.iter().map(|b| b.ty))
        };
        let test = |k: usize| {
            mk(
                ExprKind::InstanceOf {
                    expr: Box::new(u.clone()),
                    class: hir::ClassId(k as u32),
                },
                Ty::Bool,
                span,
            )
        };
        let mut items: Vec<(usize, hir::Expr)> = classes.into_iter().zip(branches).collect();
        let (_, last) = items.pop().expect("two members");
        if void {
            let mut acc = vec![hir::Stmt::Expr(last)];
            for (k, b) in items.into_iter().rev() {
                acc = vec![hir::Stmt::If {
                    cond: test(k),
                    then: vec![hir::Stmt::Expr(b)],
                    else_: acc,
                }];
            }
            stmts.extend(acc);
            return Ok(seq(
                stmts,
                mk(ExprKind::Const(Const::Undefined), Ty::Void, span),
                Ty::Void,
                span,
            ));
        }
        let mut acc = self.coerce(last, ty);
        for (k, b) in items.into_iter().rev() {
            let b = self.coerce(b, ty);
            acc = mk(
                ExprKind::Cond {
                    cond: Box::new(test(k)),
                    then: Box::new(b),
                    else_: Box::new(acc),
                },
                ty,
                span,
            );
        }
        Ok(seq(stmts, acc, ty, span))
    }

    /// A call with spread arguments: `Math.max(...xs)` / `Math.min(...xs)`
    /// fold the array; a tuple spread is passed as its elements (as in
    /// TypeScript, `f(...t)` with `t: [A, B]` is `f(t[0], t[1])`). Spread
    /// operands are evaluated first, into hidden variables.
    pub(super) fn call_spread(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if !args
            .iter()
            .any(|a| matches!(a.kind, ast::ExprKind::Spread(_)))
        {
            return self.call(ctx, callee, type_args, args, span);
        }
        // (An array's `push` takes them as they are, see `push_spread`.)
        if let ast::ExprKind::Member {
            object, property, ..
        } = &callee.kind
        {
            if property.name == "push" {
                let (t, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
                if t.elem().is_some() && !t.is_readonly_array() {
                    return self.call(ctx, callee, type_args, args, span);
                }
            }
        }
        let mut stmts = Vec::new();
        let mut new_args = Vec::new();
        for a in args {
            let ast::ExprKind::Spread(inner) = &a.kind else {
                new_args.push(a.clone());
                continue;
            };
            let v = self.check_expr(ctx, inner, None);
            let ty = v.ty;
            self.temps += 1;
            let name = format!("#spread{}", self.temps);
            let local = ctx.add_local(&name, ty);
            stmts.push(hir::Stmt::Let { local, init: v });
            ctx.scopes.last_mut().expect("scope").insert(
                name.clone(),
                Binding::Local {
                    id: local,
                    mutable: false,
                },
            );
            let reader = crate::destructure::name_expr(&name, a.span);
            match crate::typeops::tuple_elems(ty) {
                Some(elems) => {
                    for i in 0..elems.len() {
                        new_args.push(ast::Expr {
                            kind: ast::ExprKind::Index {
                                object: Box::new(reader.clone()),
                                index: Box::new(crate::destructure::number(i, a.span)),
                                optional: false,
                            },
                            span: a.span,
                        });
                    }
                }
                None => new_args.push(ast::Expr {
                    kind: ast::ExprKind::Spread(Box::new(reader)),
                    span: a.span,
                }),
            }
        }
        let value = self.call(ctx, callee, type_args, &new_args, span);
        if value.ty == Ty::Error {
            return value;
        }
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    fn call(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let ast::ExprKind::Ident(name) = &callee.kind {
            if let Some(e) = self.symbol_for_call(ctx, name, args, span) {
                return e;
            }
            if let Some(Binding::Func(id)) = self.resolve_name(ctx, &name.name) {
                if self.generic_overloads.contains_key(&id) {
                    return self.concrete_generic_overload_call(
                        ctx,
                        crate::overload::OverloadTarget::Direct,
                        id,
                        &name.name,
                        type_args,
                        args,
                        span,
                    );
                }
                if !self.funcs[id.0 as usize].type_params.is_empty() {
                    return self.generic_call(ctx, id, type_args, args, span);
                }
            }
        }
        if let ast::ExprKind::Member {
            object, property, ..
        } = &callee.kind
        {
            // A function-valued field narrowed to its function type
            // (`if (o.f) o.f()` with an optional `f`).
            if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, callee) {
                if self
                    .narrowed(ctx, &key)
                    .is_some_and(|t| t.signature().is_some())
                {
                    let value = self.check_expr(ctx, callee, None);
                    return self.call_value(ctx, value, args, span);
                }
            }
            return self.method_call(ctx, object, property, type_args, args, span);
        }
        let intrinsic_fn = match &callee.kind {
            ast::ExprKind::Ident(id) => crate::prelude::IntrinsicFn::from_name(&id.name),
            _ => None,
        };
        let typed_builtin = intrinsic_fn.is_some_and(|f| f.accepts_type_args());
        if let Some(t) = type_args.first().filter(|_| !typed_builtin) {
            self.error(
                codes::TYPE_MISMATCH,
                "this function is not generic",
                t.span(),
            );
        }
        if matches!(callee.kind, ast::ExprKind::Super) {
            self.error(
                codes::SUPER,
                "`super(...)` can only be called at the top level of a derived class constructor",
                span,
            );
            return error_expr(span);
        }
        let ast::ExprKind::Ident(name) = &callee.kind else {
            let value = self.check_expr(ctx, callee, None);
            return self.call_value(ctx, value, args, span);
        };
        match self.resolve_name(ctx, &name.name) {
            Some(Binding::Local { id, .. }) if ctx.local_overloads.contains_key(&id) => {
                let sigs = ctx.local_overloads[&id].clone();
                let value = self.ident(ctx, name);
                self.overload_call_value(ctx, value, sigs, &name.name, args, span)
            }
            Some(
                Binding::Local { .. }
                | Binding::Global { .. }
                | Binding::Captured(_)
                | Binding::SelfFn,
            ) => {
                let value = self.ident(ctx, name);
                self.call_value(ctx, value, args, span)
            }
            Some(Binding::Func(id)) if self.overloads.contains_key(&id) => self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::Direct,
                id,
                &name.name,
                args,
                span,
            ),
            Some(Binding::Func(id)) => {
                if self.funcs[id.0 as usize].ret.is_none() {
                    self.ensure_checked(id, Some(span));
                }
                let id = self.rest_spec_for(id, args).unwrap_or(id);
                let (func, args) = self.finish_call(ctx, &name.name, id, args, Vec::new(), span);
                let ret = self.funcs[id.0 as usize].ret.unwrap_or(Ty::Error);
                mk(ExprKind::Call { func, args }, ret, span)
            }
            Some(Binding::Host(id))
                if self.hosts[id.0 as usize].kind == hir::HostKind::AsyncFunction =>
            {
                self.async_host_call(ctx, id, &name.name, args, span)
            }
            Some(Binding::Host(id)) => {
                let sig = self.hosts[id.0 as usize].clone();
                let args = self.check_args(ctx, &name.name, &sig.params, args, span);
                mk(ExprKind::CallHost { host: id, args }, sig.ret, span)
            }
            Some(
                Binding::Interface(_)
                | Binding::Alias(_)
                | Binding::HostClass(_)
                | Binding::Enum(_)
                | Binding::Namespace(_)
                | Binding::HostNamespace(_),
            ) => {
                self.error(
                    codes::NOT_CALLABLE,
                    format!("`{}` is a type, not a function", name.name),
                    callee.span,
                );
                error_expr(span)
            }
            Some(Binding::Class(_)) => {
                self.error(
                    codes::NOT_CALLABLE,
                    format!("class `{}` must be called with `new`", name.name),
                    callee.span,
                );
                error_expr(span)
            }
            None if intrinsic_fn.is_some() => {
                self.dispatch_intrinsic_fn(ctx, intrinsic_fn.unwrap(), type_args, args, span)
            }
            None => self.builtin_call(ctx, name, args, span),
        }
    }

    pub(crate) fn check_args(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        params: &[Ty],
        args: &[ast::Expr],
        span: Span,
    ) -> Vec<hir::Expr> {
        let optional_tail = args.len() < params.len()
            && params[args.len()..]
                .iter()
                .all(|t| t.is_nullable() || t.is_dynamic());
        if params.len() != args.len() && !optional_tail {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{name}` takes {} argument{} but {} {} given",
                    params.len(),
                    if params.len() == 1 { "" } else { "s" },
                    args.len(),
                    if args.len() == 1 { "was" } else { "were" }
                ),
                span,
            );
        }
        let mut out: Vec<hir::Expr> = args
            .iter()
            .enumerate()
            .map(|(i, a)| match params.get(i) {
                Some(&t) => self.check_expr_coerce(ctx, a, t),
                None => self.check_expr(ctx, a, None),
            })
            .collect();
        if optional_tail {
            for &t in &params[args.len()..] {
                out.push(mk(ExprKind::Const(hir::Const::Undefined), t, span));
            }
        }
        out
    }

    /// Built-in conversion functions: `i32(x)`, `f64(x)`, ...
    fn builtin_call(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        // (Only the prelude and extensions have them: user code has only
        // `number`, design doc 1.3.)
        let internal = self.in_prelude(name.span);
        let target = match name.name.as_str() {
            "i32" if internal => Ty::I32,
            "i64" if internal => Ty::I64,
            "u8" if internal => Ty::U8,
            "f32" if internal => Ty::F32,
            "f64" if internal => Ty::F64,
            _ => {
                self.error(
                    codes::UNRESOLVED_NAME,
                    format!("cannot find function `{}` in this scope", name.name),
                    name.span,
                );
                return self.failed_call(ctx, args, span);
            }
        };
        if args.len() != 1 {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{}` takes 1 argument but {} were given",
                    name.name,
                    args.len()
                ),
                span,
            );
            return error_expr(span);
        }
        // The argument is checked on its own: `i32(4294967297)` converts the
        // `number` 4294967297 rather than requiring the literal to fit.
        let x = self.check_expr(ctx, &args[0], None);
        // `Number(b)` on a bigint: its value as a `number`.
        let mut x = if self.is_bigint(x.ty) && target.is_numeric() {
            self.bigint_call("toNumber", vec![x], span)
        } else {
            x
        };
        // (A literal type as its base, the same representation: `"10" |
        // "25"` converts as a `string`.)
        if x.ty.non_null() == x.ty && x.ty.widened() != x.ty && !x.ty.widened().is_union() {
            x.ty = x.ty.widened();
        }
        match (x.ty, target) {
            (Ty::Error, _) => error_expr(span),
            (from, to) if from == to => x,
            (_, Ty::Str) => self.stringify(ctx, x),
            (_, Ty::Bool) => self.truthy(x),
            (from, to) if (from.is_numeric() || from == Ty::Bool || from == Ty::Str) => {
                let x = if from == Ty::Str || from == Ty::Bool {
                    mk(ExprKind::Convert(Box::new(x)), Ty::F64, span)
                } else {
                    x
                };
                if x.ty == to {
                    x
                } else {
                    mk(ExprKind::Convert(Box::new(x)), to, span)
                }
            }
            // `Number(x)` of an `any` / `unknown` or a union: converted at
            // run time by its kind (prelude `__toNumber`).
            (from, to)
                if (from.is_dynamic() || from.is_union() || from.is_nullish())
                    && to.is_numeric() =>
            {
                let n = self.call_prelude_fn_hir(
                    crate::prelude::PreludeFn::ToNumber,
                    &[],
                    vec![x],
                    span,
                );
                if to == Ty::F64 {
                    n
                } else {
                    mk(ExprKind::Convert(Box::new(n)), to, span)
                }
            }
            (from, to) => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("cannot convert `{from}` to `{to}`"),
                    span,
                );
                error_expr(span)
            }
        }
    }

    pub(super) fn class_by_name(&mut self, name: &ast::Ident) -> Option<usize> {
        match self.module_get(&name.name) {
            Some(Binding::Class(c)) => Some(c),
            _ => {
                self.error(
                    codes::NOT_A_CLASS,
                    format!("`{}` is not a class", name.name),
                    name.span,
                );
                None
            }
        }
    }

    fn new_object(
        &mut self,
        ctx: &mut FnCtx,
        class: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        if let Some(Binding::HostClass(h)) = self.lookup(ctx, &class.name) {
            let Some(ctor) = self.host_member(h.0, None) else {
                self.error(
                    codes::NOT_CALLABLE,
                    format!("host class `{}` cannot be created with `new`", class.name),
                    class.span,
                );
                return self.failed_call(ctx, args, span);
            };
            let sig = self.hosts[ctor.0 as usize].clone();
            let args = self.check_args(ctx, &class.name, &sig.params, args, span);
            return mk(ExprKind::CallHost { host: ctor, args }, sig.ret, span);
        }
        // A variable / parameter / member holding a class value (`new Ctor(x)`
        // or `new obj.Ctor(x)`).
        if !class.name.contains('.') {
            if matches!(
                self.lookup(ctx, &class.name),
                Some(Binding::Local { .. } | Binding::Captured(_) | Binding::Global { .. })
            ) {
                let callee = Self::dotted_to_expr(class);
                return self.new_from_value(ctx, &callee, type_args, args, span);
            }
        } else if !matches!(self.module_get(&class.name), Some(Binding::Class(_))) {
            let callee = Self::dotted_to_expr(class);
            return self.new_from_value(ctx, &callee, type_args, args, span);
        }
        let Some(mut c) = self.class_by_name(class) else {
            return self.failed_call(ctx, args, span);
        };
        // `new Set(iterable)` and `new Map(iterable)`: materialize non-array
        // iterables (Set, Map, Generator, string, custom `[Symbol.iterator]()`)
        // via `[...iterable]` so constructor parameter and type inference work.
        let spread_args;
        let args = if matches!(self.classes[c].name.as_str(), "Set" | "Map")
            && args.len() == 1
            && !matches!(args[0].kind, ast::ExprKind::Array(_))
        {
            let (probed_ty, _) = self.speculate(|c| c.check_expr(ctx, &args[0], None).ty);
            let is_non_array_iterable = probed_ty != Ty::Error
                && probed_ty != Ty::Undefined
                && probed_ty.non_null().elem().is_none()
                && (probed_ty == Ty::Str
                    || crate::typeops::tuple_elems(probed_ty).is_some()
                    || self.iter_elem(probed_ty, args[0].span).is_some());
            if is_non_array_iterable {
                let s = args[0].span;
                spread_args = vec![ast::Expr {
                    kind: ast::ExprKind::Array(vec![ast::Expr {
                        kind: ast::ExprKind::Spread(Box::new(args[0].clone())),
                        span: s,
                    }]),
                    span: s,
                }];
                spread_args.as_slice()
            } else {
                args
            }
        } else {
            args
        };
        if !self.classes[c].type_params.is_empty() {
            let tys = if type_args.is_empty() {
                self.infer_class_args(ctx, c, args, expected, span)
            } else {
                Some(type_args.iter().map(|t| self.resolve_type(t)).collect())
            };
            match tys.and_then(|tys| self.instantiate_class(c, tys, span)) {
                Some(i) => c = i,
                None => {
                    return self.failed_call(ctx, args, span);
                }
            }
        } else if let Some(t) = type_args.first() {
            self.error(
                codes::TYPE_MISMATCH,
                format!("class `{}` is not generic", class.name),
                t.span(),
            );
        }
        if self.classes[c].is_abstract {
            self.error(
                codes::ABSTRACT,
                format!(
                    "cannot create an instance of abstract class `{}`",
                    class.name
                ),
                span,
            );
        }
        self.resolve_class(c);
        let access = self.classes[c].ctor_access;
        self.check_access(ctx, access, c, "constructor", span);
        let ctor = self.classes[c].ctor;
        if self.overloads.contains_key(&ctor) {
            return self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::New {
                    class: hir::ClassId(c as u32),
                    ty: self.classes[c].ty,
                },
                ctor,
                &class.name,
                args,
                span,
            );
        }
        let (ctor, args) = self.finish_call(ctx, &class.name, ctor, args, Vec::new(), span);
        mk(
            ExprKind::New {
                class: hir::ClassId(c as u32),
                ctor,
                args,
            },
            self.classes[c].ty,
            span,
        )
    }

    pub(crate) fn method_ret(&mut self, func: hir::FuncId, span: Span) -> Ty {
        if self.funcs[func.0 as usize].ret.is_none() {
            self.ensure_checked(func, Some(span));
        }
        self.funcs[func.0 as usize].ret.unwrap_or(Ty::Error)
    }

    pub(crate) fn instance_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        method: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let Some(m) = self.classes[class].method(&method.name).cloned() else {
            if self.classes[class].field(&method.name).is_some()
                || self.has_accessor(class, &method.name)
            {
                let value = self.field_read(ctx, obj, class, method, span);
                return self.call_value(ctx, value, args, span);
            }
            let what = format!("type `{}` has no method `{}`", obj.ty, method.name);
            self.error(codes::NO_PROPERTY, what, method.span);
            return self.failed_call(ctx, args, span);
        };
        self.check_access(ctx, m.access, m.owner, &method.name, method.span);
        if self.overloads.contains_key(&m.func) {
            return self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::Instance {
                    obj,
                    class,
                    method: &m,
                },
                m.func,
                &method.name,
                args,
                span,
            );
        }
        let ret = self.method_ret(m.func, span);
        let (callee, rest) = self.finish_call(ctx, &method.name, m.func, args, Vec::new(), span);
        let mut all = vec![obj];
        all.extend(rest);
        let kind = self.virtual_call(class, m.as_ref(), callee, all);
        mk(kind, ret, span)
    }

    fn super_method_call(
        &mut self,
        ctx: &mut FnCtx,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let parent = ctx.this_class.and_then(|c| self.classes[c].parent);
        let Some(parent) = parent else {
            self.error(
                codes::SUPER,
                "`super.method(...)` can only be used in methods of a derived class",
                span,
            );
            return error_expr(span);
        };
        if let Some(g) = self.classes[parent]
            .generic_methods
            .iter()
            .find(|g| g.name == method.name && !g.is_static)
            .cloned()
        {
            // `super.m<T>()` calls the base implementation directly.
            let this = mk(
                ExprKind::Load(Place::Local(hir::LocalId(0))),
                self.classes[parent].ty,
                span,
            );
            return self.generic_direct_call(ctx, Some(this), g, type_args, args, span);
        }
        let Some(m) = self.classes[parent].method(&method.name).cloned() else {
            self.error(
                codes::NO_PROPERTY,
                format!("the base class has no method `{}`", method.name),
                method.span,
            );
            return error_expr(span);
        };
        if m.is_abstract {
            self.error(
                codes::ABSTRACT,
                format!("`{}` is abstract in the base class", method.name),
                method.span,
            );
            return error_expr(span);
        }
        self.check_access(ctx, m.access, m.owner, &method.name, method.span);
        let this = mk(
            ExprKind::Load(Place::Local(hir::LocalId(0))),
            self.classes[parent].ty,
            span,
        );
        if self.generic_overloads.contains_key(&m.func) {
            return self.concrete_generic_overload_call(
                ctx,
                crate::overload::OverloadTarget::Super { this },
                m.func,
                &method.name,
                type_args,
                args,
                span,
            );
        }
        if self.overloads.contains_key(&m.func) {
            return self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::Super { this },
                m.func,
                &method.name,
                args,
                span,
            );
        }
        let ret = self.method_ret(m.func, span);
        // `super.m()` always calls the base implementation directly.
        let (func, rest) = self.finish_call(ctx, &method.name, m.func, args, Vec::new(), span);
        let mut all = vec![this];
        all.extend(rest);
        mk(ExprKind::Call { func, args: all }, ret, span)
    }

    pub(crate) fn static_call(
        &mut self,
        ctx: &mut FnCtx,
        class: usize,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let Some(g) = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == method.name && g.is_static)
            .cloned()
        {
            return self.generic_direct_call(ctx, None, g, type_args, args, span);
        }
        if let Some(StaticMember::Method {
            func,
            access,
            owner,
        }) = self.classes[class].statics.get(&method.name).copied()
        {
            if self.generic_overloads.contains_key(&func) {
                self.check_access(ctx, access, owner, &method.name, method.span);
                return self.concrete_generic_overload_call(
                    ctx,
                    crate::overload::OverloadTarget::Direct,
                    func,
                    &method.name,
                    type_args,
                    args,
                    span,
                );
            }
        }
        if let Some(t) = type_args.first() {
            self.error(codes::TYPE_MISMATCH, "this method is not generic", t.span());
        }
        let Some(StaticMember::Method {
            func,
            access,
            owner,
        }) = self.classes[class].statics.get(&method.name).copied()
        else {
            self.error(
                codes::NO_PROPERTY,
                format!(
                    "class `{}` has no static method `{}`",
                    self.classes[class].name, method.name
                ),
                method.span,
            );
            return self.failed_call(ctx, args, span);
        };
        self.check_access(ctx, access, owner, &method.name, method.span);
        if self.overloads.contains_key(&func) {
            return self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::Direct,
                func,
                &method.name,
                args,
                span,
            );
        }
        let ret = self.method_ret(func, span);
        let (func, args) = self.finish_call(ctx, &method.name, func, args, Vec::new(), span);
        mk(ExprKind::Call { func, args }, ret, span)
    }

    /// The type arguments and checked arguments of a call of generic
    /// method `g`.
    fn generic_method_args(
        &mut self,
        ctx: &mut FnCtx,
        g: &crate::class::GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<(Vec<Ty>, Vec<Option<hir::Expr>>)> {
        let decl = self.class_decl(g.owner);
        let m = &decl.methods[g.mi];
        self.check_access(ctx, g.access, g.owner, &m.name.name, span);
        let sig = crate::generics::GenericSig {
            type_params: &m.type_params,
            params: &m.params,
            ret: m.ret.as_ref(),
            outer: self.classes[g.owner].type_args.clone(),
            ns: self.class_ns(g.owner),
        };
        self.infer_call(ctx, &sig, type_args, args, span)
    }

    /// `obj.m<T>(args)` for generic method `g` of `obj`'s class `class`: a
    /// virtual call through the instance's vtable slot when a subclass
    /// overrides the method.
    #[allow(clippy::too_many_arguments)]
    fn generic_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        g: crate::class::GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if !self.class_decl(g.owner).methods[g.mi].overloads.is_empty() {
            return self.generic_method_overload_call(ctx, obj, class, g, type_args, args, span);
        }
        let Some((tys, checked)) = self.generic_method_args(ctx, &g, type_args, args, span) else {
            return error_expr(span);
        };
        if tys.contains(&Ty::Error) {
            return error_expr(span);
        }
        // Check the type arguments first (errors are reported once).
        if self
            .instantiate_method(g.owner, g.mi, tys.clone(), span)
            .is_none()
        {
            return error_expr(span);
        }
        let slot = self.generic_slot(class, &g.name, &tys);
        let Some(&func) = self.classes[class].vtable.get(slot as usize) else {
            return error_expr(span);
        };
        let ret = self.method_ret(func, span);
        let (callee, rest) = self.finish_call(ctx, &g.name, func, args, checked, span);
        let mut all = vec![obj];
        all.extend(rest);
        let method = MethodRef {
            name: &g.name,
            type_args: Some(&tys),
            slot,
            func,
        };
        let kind = self.virtual_call(class, method, callee, all);
        mk(kind, ret, span)
    }

    /// A direct call of generic method `g` (static, or `super.m<T>()` with
    /// receiver `this`).
    fn generic_direct_call(
        &mut self,
        ctx: &mut FnCtx,
        this: Option<hir::Expr>,
        g: crate::class::GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if !self.class_decl(g.owner).methods[g.mi].overloads.is_empty() {
            return self.generic_direct_overload_call(ctx, this, g, type_args, args, span);
        }
        let Some((tys, checked)) = self.generic_method_args(ctx, &g, type_args, args, span) else {
            return error_expr(span);
        };
        if tys.contains(&Ty::Error) {
            return error_expr(span);
        }
        let Some(func) = self.instantiate_method(g.owner, g.mi, tys, span) else {
            return error_expr(span);
        };
        if matches!(
            self.funcs[func.0 as usize].source,
            crate::FuncSource::Abstract
        ) {
            self.error(
                codes::ABSTRACT,
                format!("`{}` is abstract in the base class", g.name),
                span,
            );
            return error_expr(span);
        }
        let ret = self.method_ret(func, span);
        let (func, rest) = self.finish_call(ctx, &g.name, func, args, checked, span);
        let mut all: Vec<hir::Expr> = this.into_iter().collect();
        all.extend(rest);
        mk(ExprKind::Call { func, args: all }, ret, span)
    }
}
