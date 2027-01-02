//! Calls and `new`.

use super::{deref, ops::str_literal_as_string};
use crate::{
    diagnostics::{codes, names, Diagnostic, Span},
    hir,
    hir::{CmpOp, Const, ExprKind, Place, Ty},
    syntax::ast,
    types::{
        class::StaticMember,
        hir_build::{error_expr, is_callable, mk, seq},
        narrow::{Base, NKey},
        overriding::MethodRef,
        Binding, Checker, FnCtx,
    },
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

/// The types of the built-in values that have the methods looked for on an
/// `any` value, and how one of each is told: for those whose call checks, a
/// method of theirs (the prelude's or built in, `push`).
pub(super) fn any_receivers(method: &str) -> Vec<(Ty, hir::TypeTest)> {
    use hir::TypeTest as Test;
    let any_array = Ty::array(Ty::Any);
    // (A method changing an array works on the array itself, so on one
    // stored as its type is: one of numbers as an `any[]` would be
    // converted into a copy. Others read a copy as well.)
    if is_array_mutator(method) {
        vec![
            (any_array, Test::RefArray),
            (Ty::array(Ty::F64), Test::PrimArray(Ty::F64)),
            (Ty::array(Ty::Bool), Test::PrimArray(Ty::Bool)),
        ]
    } else {
        vec![
            (Ty::Str, Test::Str),
            (any_array, Test::Array),
            (Ty::F64, Test::Number),
            (Ty::Bool, Test::Prim(Ty::Bool)),
        ]
    }
}

/// The prelude's function giving an element of an array spread into arguments.
const ARGUMENT_AT: &str = "__argumentAt";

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

    /// What a call of a built-in class without `new` does: `Error("m")`,
    /// `Array(3)`, `RegExp("a")` create an object as with it, `Date()` is
    /// the current time as a string. (Other classes cannot be called.)
    pub(crate) fn called_class(
        &mut self,
        ctx: &FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
    ) -> Option<ast::Expr> {
        let ast::ExprKind::Ident(name) = &callee.kind else {
            return None;
        };
        let e = |kind| ast::Expr {
            kind,
            span: callee.span,
        };
        let new = |args: &[ast::Expr]| {
            e(ast::ExprKind::New {
                class: name.clone(),
                type_args: type_args.to_vec(),
                args: args.to_vec(),
            })
        };
        let binding = self.lookup(ctx, &name.name);
        if name.name == "Array" && matches!(binding, None | Some(Binding::Namespace(_))) {
            return Some(new(args));
        }
        let Some(Binding::Class(class)) = binding else {
            return None;
        };
        let builtin = |name| self.prelude_get(name) == binding;
        let error = self
            .error_class()
            .is_some_and(|c| self.is_subclass(class, c));
        if builtin(&name.name) && error || builtin("RegExp") {
            return Some(new(args));
        }
        builtin("Date").then(|| {
            e(ast::ExprKind::Call {
                callee: Box::new(e(ast::ExprKind::Member {
                    object: Box::new(new(&[])),
                    property: ast::Ident {
                        name: "toString".into(),
                        span: callee.span,
                    },
                    optional: false,
                })),
                type_args: Vec::new(),
                args: Vec::new(),
                optional: false,
            })
        })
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
        let spread = |a: &ast::Expr| matches!(a.kind, ast::ExprKind::Spread(_));
        if args.iter().any(spread) {
            let mut stmts = Vec::new();
            let args = self.unpacked_args(ctx, args, false, &mut stmts);
            let new = self.new_object(ctx, class, type_args, &args, expected, span);
            let new = self.stage_captures(ctx, new);
            let ty = new.ty;
            return seq(stmts, new, ty, span);
        }
        let new = self.new_object(ctx, class, type_args, args, expected, span);
        self.stage_captures(ctx, new)
    }

    /// The call of `callee`, an `any` value, or of its method `method` (a
    /// name, or one found when it runs), at run time: each argument as it is,
    /// or an array of all of them when some are spread.
    pub(crate) fn any_call(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        method: Option<Result<(&str, Span), hir::Expr>>,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let name = method.map(|name| match name {
            Ok((name, at)) => {
                self.any_called.insert(name.to_string());
                Self::str_const(name, at)
            }
            Err(key) => key,
        });
        let mut all = vec![callee];
        if (args.iter()).any(|a| matches!(a.kind, ast::ExprKind::Spread(_))) {
            let list = ast::Expr {
                kind: ast::ExprKind::Array(args.to_vec()),
                span,
            };
            // (All of them in one array already: they are read before the
            // call.)
            let alone = match args {
                [ast::Expr {
                    kind: ast::ExprKind::Spread(alone),
                    ..
                }] => Some(&**alone).filter(|alone| {
                    let (is, _) = self.speculate(|c| c.check_expr(ctx, alone, None).ty);
                    is == Ty::array(Ty::Any)
                }),
                _ => None,
            };
            let list = match alone {
                Some(alone) => self.check_expr(ctx, alone, None),
                None => self.check_expr(ctx, &list, Some(Ty::array(Ty::Any))),
            };
            all.push(
                name.unwrap_or_else(|| mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)),
            );
            all.push(list);
            return self.any_prim(hir::InstPrim::ReflectSpread, all, span);
        }
        let op = match name {
            Some(_) => hir::InstPrim::ReflectCall,
            None => hir::InstPrim::ReflectApply,
        };
        all.extend(name);
        for a in args {
            let literal = matches!(a.kind, ast::ExprKind::Array(_) | ast::ExprKind::Object(_));
            let outer = std::mem::replace(&mut self.literal_to_any, literal);
            all.push(self.check_expr(ctx, a, None));
            self.literal_to_any = outer;
        }
        self.any_prim(op, all, span)
    }

    /// `object[index](args)` of an `any` value whose key is a string or a
    /// symbol: its method of that name.
    fn keyed_any_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        index: &ast::Expr,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        if self.object_ty(ctx, object) != Some(Ty::Any) {
            return None;
        }
        if let Some(name) = self.static_prop_key(ctx, index) {
            // (`handlers[0](x)`: an element, no method.)
            if crate::diagnostics::names::array_index(&name).is_some() {
                return None;
            }
            let method = ast::Ident {
                name,
                span: index.span,
            };
            return Some(self.method_call(ctx, object, &method, &[], args, span));
        }
        let (key, _) = self.speculate(|c| c.check_expr(ctx, index, None).ty);
        // (A function of the program may take the object it is called on.)
        let by_value = self.module.receivers && !self.in_prelude(span);
        if key.is_numeric() || key == Ty::Error || by_value {
            return None;
        }
        let object = self.check_expr(ctx, object, None);
        let key = self.check_dict_key(ctx, index);
        // (What calls that of the prelude has named it.)
        if !self.in_prelude(span) {
            self.note_called_by_key();
        }
        self.any_call(ctx, object, Some(Err(key)), args, span)
            .into()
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

    pub(super) fn method_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let given_receiver = std::mem::take(&mut self.given_receiver);
        if matches!(object.kind, ast::ExprKind::Super) {
            return self.super_method_call(ctx, method, type_args, args, span);
        }
        if let ast::ExprKind::Ident(id) = &object.kind {
            if let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) {
                // (`static f = () => 1;`.)
                let statics = &self.classes[c].statics;
                let field = matches!(statics.get(&method.name), Some(StaticMember::Field { .. }))
                    || statics.contains_key(&names::getter(&method.name));
                if field {
                    let function = ast::Expr {
                        kind: ast::ExprKind::Member {
                            object: Box::new(object.clone()),
                            property: method.clone(),
                            optional: false,
                        },
                        span: object.span.to(method.span),
                    };
                    let f = self.check_expr(ctx, &function, None);
                    return self.call_value(ctx, f, args, span);
                }
                return self.static_call(ctx, c, method, type_args, args, span);
            }
        }
        if let Some(e) = self.prototype_method_call(ctx, object, method, args, span) {
            return e;
        }
        if let Some(e) = self.is_prototype_of(ctx, object, method, args, span) {
            return e;
        }
        if let Some(e) = self.function_method_call(ctx, object, method, args, span) {
            return e;
        }
        if args.len() == 2 {
            let mut before = Vec::new();
            ctx.scopes.push(Default::default());
            let bound = self.bound_callback(ctx, object, method, args, &mut before);
            let call = bound.map(|args| {
                let call = self.method_call(ctx, object, method, type_args, &args, span);
                let ty = call.ty;
                seq(before, call, ty, span)
            });
            ctx.scopes.pop();
            if let Some(call) = call {
                return call;
            }
        }
        let obj = self.check_expr(ctx, object, None);
        let takes = self.module.receivers || self.borrowed_methods.contains(&method.name);
        let given_receiver = given_receiver
            || matches!(&object.kind, ast::ExprKind::Ident(id) if id.name == super::adapter::BOUND_OBJECT);
        // (`f.call(x)` of an `any` value: see `any_function_method`.)
        let of_function = matches!(method.name.as_str(), "call" | "apply" | "bind");
        let takes = takes && !(of_function && obj.ty == Ty::Any);
        if takes && !given_receiver && self.function_field(obj.ty, &method.name) {
            return self.field_call(ctx, obj, method, args, span);
        }
        self.method_call_on(ctx, obj, method, type_args, args, span)
    }

    /// An array method on a tuple (a fixed-length struct): the methods
    /// that do not modify the receiver run on an array of its elements
    /// (`[#t[0], .., #t[n-1]].m(args)`, the same result as in JS); those
    /// that modify it are for one stored as an array.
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
        let mutates = is_array_mutator(&method.name);
        // A tuple stored as an array: read as an array of the union of its
        // elements (literal types kept: `(["a", "b"] as const).map(...)`),
        // and changed as one (the values written are checked at run time).
        if let Some(arr) = obj.ty.tuple_array() {
            let mut obj = obj;
            obj.ty = match mutates {
                true => arr,
                false => Ty::readonly_array(arr.elem().expect("array type")),
            };
            return self.method_call_on(ctx, obj, method, type_args, args, span);
        }
        if mutates {
            let (name, ty) = (&method.name, obj.ty);
            let message = format!("`{name}` changes `{ty}`, which is not stored as an array");
            let error = Diagnostic::error(codes::TYPE_MISMATCH, message).with_span(method.span);
            let help = format!("copy it into an array first: `[...t].{name}(...)`");
            self.diags.push(error.with_help(help));
            return self.failed_call(ctx, args, span);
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
                    index: Box::new(crate::types::destructure::number(i, span0)),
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

    /// The arguments of `then`, `catch` or `finally` of a promise where some
    /// may be missing (`undefined` or `null`): with functions that do what
    /// is done without one. `None` when none may.
    fn settled_args(
        &mut self,
        ctx: &mut FnCtx,
        (promise, method): (Ty, &str),
        args: &[ast::Expr],
        span: Span,
    ) -> Option<Vec<ast::Expr>> {
        let mut missing = |i: usize| {
            let Some(arg) = args.get(i) else {
                return Some(Ty::Undefined);
            };
            if matches!(
                arg.kind,
                ast::ExprKind::Lambda(_) | ast::ExprKind::Spread(_)
            ) {
                return None;
            }
            let (ty, _) = self.speculate(|c| c.check_expr(ctx, arg, None).ty);
            (ty.is_nullish() || (!ty.is_dynamic() && ty.non_null() != ty)).then_some(ty)
        };
        let first = missing(0);
        let e = |kind| ast::Expr { kind, span };
        let or = |arg: &ast::Expr, other: ast::Expr| {
            e(ast::ExprKind::Logical {
                op: ast::LogicalOp::Coalesce,
                lhs: Box::new(arg.clone()),
                rhs: Box::new(other),
            })
        };
        if method != "then" {
            // (One that may be missing: not given then.)
            return match first {
                Some(t) if t.is_nullish() => Some(Vec::new()),
                _ => None,
            };
        }
        let second = missing(1).filter(|_| args.len() > 1);
        if first.is_none() && second.is_none() {
            return None;
        }
        let name = |name: &str| crate::types::destructure::name_expr(name, span);
        let lambda = |param: &str, ty: Option<Ty>, value: ast::Expr| {
            e(ast::ExprKind::Lambda(Box::new(ast::Lambda {
                name: None,
                inferred_name: None,
                params: vec![ast::Param {
                    name: ast::Ident {
                        name: param.into(),
                        span,
                    },
                    ty: ty.map(|t| ast::TypeExpr::Internal(t.to_raw(), span)),
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: None,
                body: ast::LambdaBody::Expr(Box::new(value)),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            })))
        };
        let call = |callee: ast::Expr, arg: ast::Expr| {
            e(ast::ExprKind::Call {
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: vec![arg],
                optional: false,
            })
        };
        let on_value = match first {
            Some(t) if t.is_nullish() => lambda("#v", None, name("#v")),
            // `((f) => (v) => f ? f(v) : v)(given)`.
            Some(t) => {
                let of = self.promise_elem(promise);
                let given = e(ast::ExprKind::Cond {
                    cond: Box::new(name("#f")),
                    then: Box::new(call(name("#f"), name("#v"))),
                    else_: Box::new(name("#v")),
                });
                let made = lambda("#f", Some(t), lambda("#v", of, given));
                call(made, args[0].clone())
            }
            None => args[0].clone(),
        };
        let mut out = vec![on_value];
        match (args.get(1), second) {
            (None, _) => {}
            (Some(_), Some(t)) if t.is_nullish() => {}
            (Some(arg), Some(_)) => out.push(or(
                arg,
                crate::types::destructure::name_expr("undefined", span),
            )),
            (Some(arg), None) => out.push(arg.clone()),
        }
        // (Both missing: the same promise.)
        let none = |t: Option<Ty>, i: usize| args.len() <= i || t.is_some_and(Ty::is_nullish);
        if none(first, 0) && none(second, 1) {
            return Some(Vec::new());
        }
        Some(out)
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

    /// `x.m(args)` on an `any` value where strings, arrays (of `any`),
    /// numbers, booleans or all objects have a method `m` (the call checks
    /// on them): a test of what the value is at run time, calling the method
    /// of the one it is (checked as a call on that type), and the method
    /// looked up by name otherwise.
    fn any_builtin_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        use hir::TypeTest as Test;
        let is_spread = |a: &ast::Expr| matches!(a.kind, ast::ExprKind::Spread(_));
        if args.iter().any(is_spread) {
            return self.any_builtin_spread_call(ctx, obj, method, args, span);
        }
        let candidates = any_receivers(&method.name);
        self.temps += 1;
        let local = ctx.add_local(&format!("#tmp{}", self.temps), Ty::Any);
        let load = mk(ExprKind::Load(Place::Local(local)), Ty::Any, span);
        let type_test = |test| {
            let expr = Box::new(load.clone());
            mk(ExprKind::TypeTest { expr, test }, Ty::Bool, span)
        };
        // (Arguments of other types than the elements of an array of
        // primitives: checked when the call is made.)
        let as_any = |a: &ast::Expr| ast::Expr {
            kind: ast::ExprKind::As {
                expr: Box::new(a.clone()),
                ty: ast::TypeExpr::Named(ast::Ident {
                    name: "any".into(),
                    span: a.span,
                }),
            },
            span: a.span,
        };
        let dynamic_args: Vec<ast::Expr> = args.iter().map(as_any).collect();
        let mut branches = Vec::new();
        for (t, test) in candidates {
            let recv = self.narrow_checked(load.clone(), t);
            let mut attempt = |args: &[ast::Expr]| {
                let recv = recv.clone();
                self.speculate(|c| c.method_call_on(ctx, recv, method, type_args, args, span))
            };
            let (mut call, mut d) = attempt(args);
            if d.has_errors() && matches!(test, Test::PrimArray(_)) {
                (call, d) = attempt(&dynamic_args);
            }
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
            branches.push((type_test(test), value));
        }
        // (A method all objects have, unless it has one of its own.)
        if self.has_object_method(&method.name) {
            let recv = self.coerce(load.clone(), Ty::Unknown);
            let key = Self::str_const(&method.name, method.span);
            let own = self.intrinsic(
                hir::Intrinsic::AnyHas,
                vec![recv.clone(), key],
                Ty::Bool,
                span,
            );
            let by_name = mk(
                ExprKind::Logical {
                    and: false,
                    lhs: Box::new(type_test(Test::Nullish)),
                    rhs: Box::new(own),
                },
                Ty::Bool,
                span,
            );
            let test = mk(
                ExprKind::Unary {
                    op: hir::UnOp::Not,
                    expr: Box::new(by_name),
                },
                Ty::Bool,
                span,
            );
            let (call, d) = self
                .speculate(|c| c.proto_call_of(ctx, "Object", recv, method, type_args, args, span));
            if let (Ok(call), false) = (call, d.has_errors()) {
                self.diags.extend(d);
                let value = self.coerce(call, Ty::Any);
                branches.push((test, value));
            }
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
        // (Parameters without a type, `v.map((x) => ...)`: those of the
        // calls above; `any` in this one.)
        let args: Vec<ast::Expr> = args.iter().map(with_any_params).collect();
        let named = Some(Ok((method.name.as_str(), method.span)));
        let mut result = self.any_call(ctx, load.clone(), named, &args, span);
        for (test, value) in branches.into_iter().rev() {
            result = mk(
                ExprKind::Cond {
                    cond: Box::new(test),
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
    /// Whether `valueOf` of a value of type `ty` is `Object`'s or gives the
    /// same.
    fn values_of_itself(&mut self, ty: Ty) -> bool {
        let known = !matches!(ty, Ty::Any | Ty::Unknown | Ty::Error) && !ty.is_union();
        known
            && crate::types::proto::proto_class(ty).is_none()
            && self.type_has_prop(ty, "valueOf") == crate::types::narrow::PropPresence::Never
    }

    pub(crate) fn method_call_on(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let mut obj = str_literal_as_string(crate::types::hir_build::used(obj));
        if let Some((array, fields)) = obj.ty.array_ext() {
            if fields.iter().all(|f| f.0 != method.name) {
                obj.ty = array;
            }
        }
        // (Of the groups of a match: an array of them, some of which are
        // groups too.)
        if obj.ty.is_match() {
            let some = Ty::array(obj.ty.elem().expect("an array"));
            obj.ty = some;
            let outer = std::mem::replace(&mut self.takes_groups, true);
            let mut result = self.method_call_on(ctx, obj, method, type_args, args, span);
            self.takes_groups = outer;
            if result.ty == some {
                result.ty = Ty::match_groups();
            }
            return result;
        }
        // What every object has, of an `object`: found by name.
        if obj.ty == Ty::AnyObject {
            let ret = match method.name.as_str() {
                "toString" | "toLocaleString" => Some(Ty::Str),
                "hasOwnProperty" | "isPrototypeOf" | "propertyIsEnumerable" => Some(Ty::Bool),
                _ => None,
            };
            if let Some(ret) = ret {
                let obj = self.coerce(obj, Ty::Any);
                let value = self.method_call_on(ctx, obj, method, type_args, args, span);
                return self.coerce(value, ret);
            }
        }
        // A method of `never` (unreachable code): its arguments are checked,
        // the result is `never`.
        if obj.ty == Ty::Never {
            let stmts = args
                .iter()
                .map(|a| hir::Stmt::Expr(self.check_expr(ctx, a, None)))
                .collect();
            return seq(stmts, obj, Ty::Never, span);
        }
        if let Some(elems) = crate::types::typeops::tuple_elems(obj.ty) {
            if !elems.is_empty() {
                return self.tuple_method(ctx, obj, elems.len(), method, type_args, args, span);
            }
        }
        let obj = match self.search_by_any(ctx, obj, method, args, span) {
            Ok(found) => return found,
            Err(obj) => obj,
        };
        // (`pairs.concat([["a", 1]])`: the literal is an array of what the
        // array is of.)
        let joined = (obj.ty.elem())
            .filter(|t| method.name == "concat" && t.members().iter().any(|m| m.is_tuple()));
        if let Some(elem) = joined {
            let array = Ty::array(elem);
            let typed = args.iter().map(|a| match &a.kind {
                ast::ExprKind::Array(_) => {
                    let ty = ast::TypeExpr::Internal(array.to_raw(), a.span);
                    let as_array = ast::ExprKind::As {
                        expr: Box::new(a.clone()),
                        ty,
                    };
                    let (e, d) = self.speculate(|c| c.check_expr(ctx, a, Some(array)).ty);
                    match !d.has_errors() && e == array {
                        true => ast::Expr {
                            kind: as_array,
                            span: a.span,
                        },
                        false => a.clone(),
                    }
                }
                _ => a.clone(),
            });
            let typed: Vec<ast::Expr> = typed.collect();
            return self.method_call_typed(ctx, obj, method, type_args, &typed, span);
        }
        self.method_call_typed(ctx, obj, method, type_args, args, span)
    }

    fn method_call_typed(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let obj = self.as_one_array(obj);
        let obj = self.as_one_promise(obj);
        // (`string | string[]`: the method of the one it is.)
        let text_or_list = |m: Ty| m.repr() == Ty::Str || m.elem().is_some();
        let obj = match obj.ty.is_union() && obj.ty.members().into_iter().all(text_or_list) {
            true => {
                let call = |c: &mut Self, ctx: &mut FnCtx, one| {
                    c.method_call_on(ctx, one, method, type_args, args, span)
                };
                match self.of_each_kind(ctx, obj, span, call) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                }
            }
            false => obj,
        };
        if matches!(method.name.as_str(), "then" | "catch" | "finally")
            && self.promise_elem(obj.ty).is_some()
        {
            match self.settled_args(ctx, (obj.ty, &method.name), args, span) {
                Some(args) if args.is_empty() => return obj,
                Some(args) => {
                    return self.method_call_on(ctx, obj, method, type_args, &args, span);
                }
                None => {}
            }
        }
        let obj = match self.generic_class_method_call(ctx, obj, method, type_args, args, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        let own = self.class_index(obj.ty).is_none_or(|c| {
            self.classes[c].method(&method.name).is_some()
                || self.classes[c].field(&method.name).is_some()
        });
        let obj = match own {
            true => obj,
            false => match self.class_proto_call(ctx, obj, method, type_args, args, span) {
                Ok(e) => return e,
                Err(obj) => obj,
            },
        };
        // The value itself, of what is given no other primitive value.
        if method.name == "valueOf" && args.is_empty() && self.values_of_itself(obj.ty) {
            return obj;
        }
        // (A generic method of the standard library's: see `proto_call`.)
        let proto_generic = crate::types::proto::proto_class(obj.ty).is_some_and(|c| {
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
            if matches!(method.name.as_str(), "call" | "apply" | "bind") {
                return self.any_function_method(ctx, obj, method, args, span);
            }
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
            let named = Some(Ok((method.name.as_str(), method.span)));
            return self.any_call(ctx, obj, named, args, span);
        }
        if obj.ty.is_dynamic() {
            return self.report_uncallable(ctx, obj, args, span);
        }
        let obj = match obj.ty.is_nullable() {
            true => self.assumed(ctx, obj),
            false => obj,
        };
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
            let e = self.instance_call(ctx, obj, class, method, args, span);
            return self.as_receiver(class, class, &method.name, e);
        }
        if let Some(class) = self.host_class_of(obj.ty) {
            return self.host_method_call(ctx, obj, class, method, args, span);
        }
        if obj.ty.is_structural() {
            let ty = obj.ty;
            // (`const J = JSON; J.parse(s)`.)
            if self.is_typeof_json(obj.ty, span) {
                let ex = |kind| Box::new(ast::Expr { kind, span });
                let callee = ex(ast::ExprKind::Member {
                    object: ex(ast::ExprKind::Ident(ast::Ident::prelude("JSON", span))),
                    property: method.clone(),
                    optional: false,
                });
                let call = ast::ExprKind::Call {
                    optional: false,
                    callee,
                    type_args: Vec::new(),
                    args: args.to_vec(),
                };
                return self.check_expr(ctx, &ex(call), None);
            }
            return match self.iface_call(ctx, obj, method, type_args, args, span) {
                Some(e) => self.as_interface(ty, &method.name, e),
                None => error_expr(span),
            };
        }
        // A union of arrays (or tuples stored as arrays) whose elements
        // have one representation (`["a", "b"] | ["c", "d"]`): read as an
        // array of the union of their elements.
        let mut obj = obj;
        if obj.ty.is_union() && !is_array_mutator(&method.name) {
            obj = self.union_arrays_as_array(obj);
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
            if method.name == "push" {
                self.note_values_written(&obj, elem, span);
            }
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
        // An entry of a dictionary: `table["name"](args)`.
        if let Some(v) = obj.ty.dict_value() {
            // (`hasOwnProperty` is not one.)
            let of_objects = ("Object".to_string(), method.name.clone());
            let obj = match self.proto_methods.contains_key(&of_objects) {
                true => {
                    match self.proto_call_of(ctx, "Object", obj, method, type_args, args, span) {
                        Ok(e) => return e,
                        Err(obj) => obj,
                    }
                }
                false => obj,
            };
            // (One of an object used as a dictionary may be its class's.)
            if v.is_dynamic() {
                let obj = seq(Vec::new(), obj, Ty::Any, span);
                let method = Some(Ok((&*method.name, method.span)));
                return self.any_call(ctx, obj, method, args, span);
            }
            let key = Self::str_const(&method.name, method.span);
            let entry = self.dict_read(obj, key, v, false, method.span);
            return self.call_value(ctx, entry, args, span);
        }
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
                let e = self.generic_method_call(ctx, obj, class, g, type_args, args, span);
                return Ok(self.as_receiver(class, class, &method.name, e));
            }
            if let Some(m) = self.classes[class].method(&method.name).cloned() {
                if self.generic_overloads.contains_key(&m.func) {
                    self.check_access(ctx, m.access, m.owner, &method.name, method.span);
                    return Ok(self.concrete_generic_overload_call(
                        ctx,
                        crate::types::overload::OverloadTarget::Instance {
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
        // (`const c = C; c.of(x)`: the method of the class it is.)
        let class = (self.class_typeofs.iter()).find(|(_, &t)| t == obj.ty);
        if let Some(class) = class.map(|(&c, _)| c) {
            if self.has_static_generic(class, &method.name) {
                return Ok(self.static_generic_call(ctx, obj, class, method, type_args, args, span));
            }
        }
        Err(obj)
    }

    /// Calls the generic static method `method` of `obj`, the value of
    /// `class` or of a class that extends it: found when it runs, with the
    /// result `class` declares.
    #[allow(clippy::too_many_arguments)]
    fn static_generic_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let e = |kind| ast::Expr { kind, span };
        let declared = e(ast::ExprKind::Call {
            callee: Box::new(e(ast::ExprKind::Member {
                object: Box::new(e(ast::ExprKind::Ident(self.class_decl(class).name.clone()))),
                property: method.clone(),
                optional: false,
            })),
            type_args: type_args.to_vec(),
            args: args.to_vec(),
            optional: false,
        });
        let (value, diags) = self.speculate(|c| c.check_expr(ctx, &declared, None));
        if diags.has_errors() {
            self.diags.extend(diags);
            return error_expr(span);
        }
        let obj = self.coerce(obj, Ty::Any);
        let name = Some(Ok((method.name.as_str(), method.span)));
        let call = self.any_call(ctx, obj, name, args, span);
        self.coerce(call, value.ty)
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
        self.call_host(m, all, sig.ret, span)
    }

    /// Calls `method` on a union, dispatching on what the object is
    /// ([`Checker::union_class_dispatch`]), or reports that there is no such
    /// method.
    fn union_method_call(
        &mut self,
        ctx: &mut FnCtx,
        mut obj: hir::Expr,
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
                .all(|m| self.class_index(*m).is_some() || !m.is_nullish())
        {
            let mut stmts = Vec::new();
            let shared = self.shared_args(ctx, args, &mut stmts);
            if let Some(shared) = shared {
                let r = self.union_class_dispatch(ctx, obj, span, |this, ctx, member| {
                    this.method_call_on(ctx, member, method, type_args, &shared, span)
                });
                match r {
                    Ok(value) => {
                        let ty = value.ty;
                        return seq(stmts, value, ty, span);
                    }
                    Err(o) => obj = o,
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
        if method.name == "toString" && args.is_empty() && obj.ty.signature().is_some() {
            return self.function_text(obj);
        }
        if let Some(call) = self.union_function_method(ctx, &obj, method, args, span) {
            return call;
        }
        // (What every value has, of the kinds not told apart above.)
        if obj.ty.is_union()
            && !obj.ty.is_nullable()
            && matches!(method.name.as_str(), "toString" | "toLocaleString")
        {
            let obj = self.coerce(obj, Ty::Any);
            let text = self.method_call_on(ctx, obj, method, &[], args, span);
            return self.coerce(text, Ty::Str);
        }
        self.no_method(ctx, obj, method, args, span)
    }

    /// `args` for calls of which one runs: evaluated before them, in
    /// `stmts`, unless evaluating one has no effect. `None` when one has an
    /// error.
    pub(super) fn shared_args(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        stmts: &mut Vec<hir::Stmt>,
    ) -> Option<Vec<ast::Expr>> {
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
                        c.bind_temp(ctx, x, stmts)
                    }
                })
                .collect()
        });
        (!diags.has_errors()).then_some(shared)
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
        let obj = match self.object_proto_call(ctx, obj, method, args, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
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

    /// `obj.x` / `obj.m(...)` on a union of classes, at most one array type,
    /// strings, numbers, booleans and interfaces or object types that all have
    /// the member: a test
    /// of the object for each (`instanceof`, `Array.isArray`, whether it is of
    /// the interface), each branch reading the member of that type (`access`);
    /// the result is the union of the branches' types. `Err(obj)` when `obj` is
    /// not such a union or a member does not have it.
    pub(crate) fn union_class_dispatch(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        span: Span,
        mut access: impl FnMut(&mut Self, &mut FnCtx, hir::Expr) -> hir::Expr,
    ) -> Result<hir::Expr, hir::Expr> {
        enum Test {
            Class(usize),
            Other(hir::TypeTest),
        }
        let mut members = obj.ty.members().to_vec();
        if members.len() < 2 {
            return Err(obj);
        }
        // (The interfaces and object types are the last branches, the last
        // one taken when the object is none of the others; an instance of
        // one of the classes is read as such, which gives the same
        // property.)
        let primitive = |m: Ty| match m.repr() {
            Ty::Str => Some(hir::TypeTest::Str),
            Ty::Bool => Some(hir::TypeTest::Prim(Ty::Bool)),
            t => t.is_numeric().then_some(hir::TypeTest::Number),
        };
        // (A tuple is an array too: nothing tells it from one.)
        let array = |m: Ty| m.elem().is_some() || m.is_tuple();
        let mut arrays = 0;
        for m in &members {
            if array(*m) {
                arrays += 1;
            } else if self.class_index(*m).is_none()
                && !m.is_structural()
                && primitive(*m).is_none()
            {
                return Err(obj);
            }
        }
        if arrays > 1 {
            return Err(obj);
        }
        let last =
            |c: &Self, m: Ty| !array(m) && c.class_index(m).is_none() && primitive(m).is_none();
        members.sort_by_key(|m| last(self, *m));
        // What tells each member.
        let tests: Vec<Test> = (members.iter())
            .map(|m| match (self.class_index(*m), primitive(*m)) {
                (Some(k), _) => Test::Class(k),
                _ if array(*m) => Test::Other(hir::TypeTest::Array),
                (None, Some(test)) => Test::Other(test),
                _ => Test::Other(hir::TypeTest::Iface(self.iface_id(*m))),
            })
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
        } else if branches.iter().all(|b| b.ty.is_numeric()) {
            // (An array's `length` is an `i32`, an interface's a `number`.)
            branches
                .iter()
                .map(|b| b.ty)
                .reduce(crate::types::typeops::common_type)
                .expect("two members")
        } else {
            crate::types::closure::result_of_one(branches.iter().map(|b| b.ty))
        };
        // (An object used as one of several instances of a generic class,
        // `Promise<A> | Promise<B>`, is of the one it was made as.)
        let classes: Vec<usize> = members
            .iter()
            .filter_map(|&m| self.class_index(m))
            .collect();
        let templates: Vec<_> = classes.iter().map(|&k| self.classes[k].template).collect();
        let others = |k: usize| {
            let at = classes.iter().position(|&c| c == k);
            let template = at.and_then(|at| templates[at]);
            let same = classes
                .iter()
                .zip(&templates)
                .filter(move |(c, t)| **c != k && template.is_some() && **t == template);
            same.map(|(&c, _)| c).collect::<Vec<usize>>()
        };
        let made_as_other = |k: usize| {
            let mut tests = others(k).into_iter().map(|c| {
                let expr = Box::new(u.clone());
                let test = hir::TypeTest::Instance(hir::ClassId(c as u32));
                mk(ExprKind::TypeTest { expr, test }, Ty::Bool, span)
            });
            let first = tests.next()?;
            Some(tests.fold(first, |lhs, rhs| {
                let (lhs, rhs) = (Box::new(lhs), Box::new(rhs));
                let and = false;
                mk(ExprKind::Logical { and, lhs, rhs }, Ty::Bool, span)
            }))
        };
        let test = |test: Test| {
            let other = match test {
                Test::Class(k) => made_as_other(k),
                _ => None,
            };
            let expr = Box::new(u.clone());
            let kind = match test {
                Test::Class(k) => ExprKind::InstanceOf {
                    expr,
                    class: hir::ClassId(k as u32),
                },
                Test::Other(test) => ExprKind::TypeTest { expr, test },
            };
            let of = mk(kind, Ty::Bool, span);
            let Some(other) = other else {
                return of;
            };
            let kind = ExprKind::Logical {
                and: true,
                lhs: Box::new(of),
                rhs: Box::new(mk(
                    ExprKind::Unary {
                        op: hir::UnOp::Not,
                        expr: Box::new(other),
                    },
                    Ty::Bool,
                    span,
                )),
            };
            mk(kind, Ty::Bool, span)
        };
        let mut items: Vec<(Test, hir::Expr)> = tests.into_iter().zip(branches).collect();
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
        let mut acc = self.as_result(last, ty);
        for (k, b) in items.into_iter().rev() {
            let b = self.as_result(b, ty);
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
        let to_console =
            matches!(&callee.kind, ast::ExprKind::Ident(id) if id.name.starts_with("console."));
        let mut stmts = Vec::new();
        let new_args = self.unpacked_args(ctx, args, to_console, &mut stmts);
        let value = self.call(ctx, callee, type_args, &new_args, span);
        if value.ty == Ty::Error {
            return value;
        }
        let ty = value.ty;
        seq(stmts, value, ty, span)
    }

    /// `args` with the elements of the tuples spread among them one by one;
    /// what is spread is evaluated in `stmts`.
    fn unpacked_args(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        to_console: bool,
        stmts: &mut Vec<hir::Stmt>,
    ) -> Vec<ast::Expr> {
        let mut new_args = Vec::new();
        let is_spread = |a: &ast::Expr| matches!(a.kind, ast::ExprKind::Spread(_));
        for (i, a) in args.iter().enumerate() {
            let ast::ExprKind::Spread(inner) = &a.kind else {
                // (Evaluated before what is spread after it.)
                let first = args[i..].iter().any(is_spread) && crate::syntax::visit::acts(a);
                new_args.push(match first {
                    true => {
                        let value = self.check_expr(ctx, a, None);
                        self.bind_temp(ctx, value, stmts)
                    }
                    false => a.clone(),
                });
                continue;
            };
            let mut v = self.check_expr(ctx, inner, None);
            // (A tuple whose elements may be missing is printed as an array.)
            let elems = v.ty.tuple_fields().map(|es| es.len());
            if to_console && v.ty.tuple_required() < elems {
                v.ty = v.ty.tuple_array().expect("stored as an array");
            }
            let ty = v.ty;
            self.temps += 1;
            let name = format!("{}{}", crate::types::defaults::SPREAD_TEMP, self.temps);
            let local = ctx.add_local(&name, ty);
            stmts.push(hir::Stmt::Let { local, init: v });
            ctx.scopes.last_mut().expect("scope").insert(
                name.clone(),
                Binding::Local {
                    id: local,
                    mutable: false,
                },
            );
            let reader = crate::types::destructure::name_expr(&name, a.span);
            match crate::types::typeops::tuple_elems(ty) {
                Some(elems) => {
                    for i in 0..elems.len() {
                        new_args.push(ast::Expr {
                            kind: ast::ExprKind::Index {
                                object: Box::new(reader.clone()),
                                index: Box::new(crate::types::destructure::number(i, a.span)),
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
        new_args
    }

    /// `Number()`, `String()` and `Boolean()` without a value.
    fn empty_conversion(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        if !args.is_empty() {
            return None;
        }
        let (value, ty) = match name.name.as_str() {
            "Number" => (Const::F64(0.0), Ty::F64),
            "String" => (Const::Str("".into()), Ty::Str),
            "Boolean" => (Const::Bool(false), Ty::Bool),
            _ => return None,
        };
        let found = self.lookup(ctx, &name.name);
        (found == self.prelude_get(&name.name)).then(|| mk(ExprKind::Const(value), ty, span))
    }

    /// Whether `name` is the standard library's here, none of the program's.
    fn is_of_prelude(&self, ctx: &FnCtx, name: &str) -> bool {
        let found = self.lookup(ctx, name);
        found.is_some() && found == self.prelude_get(name)
    }

    /// The arguments of a call of a function that takes any value, the first
    /// a property that may hold one of another type than its own (see
    /// [`Self::as_it_is`]; `Array.isArray(row.tags)`), as an `any`, and the
    /// interface that has to be open for it.
    fn any_argument(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
    ) -> Option<(hir::IfaceId, Vec<ast::Expr>)> {
        let (value, rest) = args.split_first()?;
        if !matches!(value.kind, ast::ExprKind::Member { .. }) || !type_args.is_empty() {
            return None;
        }
        let (of, name) = match &callee.kind {
            ast::ExprKind::Member {
                object, property, ..
            } => match &object.kind {
                ast::ExprKind::Ident(of) => (of, format!("{}.{}", of.name, property.name)),
                _ => return None,
            },
            ast::ExprKind::Ident(of) => (of, of.name.clone()),
            _ => return None,
        };
        let any = [
            "Array.isArray",
            "JSON.stringify",
            "Number.isInteger",
            "Number.isFinite",
            "Number.isNaN",
            "String",
            "Number",
            "Boolean",
        ];
        if !any.contains(&&*name) || !self.is_of_prelude(ctx, &of.name) {
            return None;
        }
        let (read, _) = self.speculate(|c| {
            let e = c.check_expr(ctx, value, None);
            c.read_as_it_is(&e)
        });
        let (iface, _) = read?;
        let any = ast::TypeExpr::Internal(Ty::Any.to_raw(), value.span);
        let mut given = vec![ast::Expr {
            kind: ast::ExprKind::As {
                expr: Box::new(value.clone()),
                ty: any,
            },
            span: value.span,
        }];
        given.extend(rest.iter().cloned());
        Some((iface, given))
    }

    pub(super) fn call(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let Some(strings) = self.template_strings(ctx, callee, args, span) {
            return strings;
        }
        let Some((iface, given)) = self.any_argument(ctx, callee, type_args, args) else {
            return self.call_with(ctx, callee, type_args, args, span);
        };
        let open = self.call_with(ctx, callee, type_args, &given, span);
        let closed = self.call_with(ctx, callee, type_args, args, span);
        Self::if_open(iface, open, closed)
    }

    /// Function expression `callee`, called at once with `args`, with the
    /// types of these for its parameters without one.
    fn typed_by_arguments(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        args: &[ast::Expr],
    ) -> Option<ast::Expr> {
        let ast::ExprKind::Lambda(lambda) = &callee.kind else {
            return None;
        };
        let untyped = |p: &ast::Param| p.ty.is_none() && p.default.is_none();
        if !lambda.params.iter().any(untyped) {
            return None;
        }
        let mut given = Vec::new();
        for arg in args {
            let (arg, spread) = match &arg.kind {
                ast::ExprKind::Spread(list) => (&**list, true),
                _ => (arg, false),
            };
            let ty = self.speculate(|c| c.check_expr(ctx, arg, None).ty).0;
            match crate::types::typeops::tuple_elems(ty) {
                Some(elems) if spread => given.extend(elems),
                _ if spread => return None,
                _ => given.push(ty.widened()),
            }
        }
        let mut lambda = lambda.clone();
        for (i, p) in lambda.params.iter_mut().enumerate() {
            if !untyped(p) {
                continue;
            }
            let ty = if p.rest {
                Ty::array(Ty::union(given.iter().skip(i).copied()))
            } else {
                // (One not given is `undefined`.)
                p.optional |= i >= given.len();
                given.get(i).copied().unwrap_or(Ty::Any)
            };
            p.ty = Some(ast::TypeExpr::Internal(ty.to_raw(), p.span));
        }
        Some(ast::Expr {
            kind: ast::ExprKind::Lambda(lambda),
            span: callee.span,
        })
    }

    /// The strings of a tagged template: made when it is first evaluated,
    /// the same ones each time.
    fn template_strings(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let made_by = ast::Ident::prelude(ast::TEMPLATE_STRINGS, span);
        if !matches!(&callee.kind, ast::ExprKind::Ident(id) if id.name == made_by.name) {
            return None;
        }
        let (strings, kept_ty) = (
            Ty::template_strings(),
            Ty::union([Ty::template_strings(), Ty::Undefined]),
        );
        self.globals.push(crate::types::GlobalInfo {
            name: format!("#template{}", self.globals.len()),
            ty: Some(kept_ty),
            span: Span::default(),
            maybe_unset: false,
        });
        let place = Place::Global(hir::GlobalId(self.globals.len() as u32 - 1));
        let kept = mk(ExprKind::Load(place.clone()), kept_ty, span);
        let made = self.call_with(ctx, callee, &[], args, span);
        let value = Box::new(self.coerce(made, kept_ty));
        let missing = ExprKind::TypeTest {
            expr: Box::new(kept.clone()),
            test: hir::TypeTest::Undefined,
        };
        let one = ExprKind::Cond {
            cond: Box::new(mk(missing, Ty::Bool, span)),
            then: Box::new(mk(ExprKind::Assign { place, value }, kept_ty, span)),
            else_: Box::new(kept),
        };
        let one = Box::new(mk(one, kept_ty, span));
        Some(mk(ExprKind::NonNull(one), strings, span))
    }

    fn call_with(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let passing_this = std::mem::take(&mut self.passing_this);
        // (`x.f!(args)`: the object is the receiver as in `x.f(args)`.)
        if let ast::ExprKind::NonNull(function) = &callee.kind {
            if let ast::ExprKind::Member { object, .. } = &function.kind {
                if let Some(object) = self.receiver_of_field(ctx, function, object) {
                    return self.non_null_field_call(ctx, object, callee, args, span);
                }
            }
        }
        // (A value that is a generic function: `o.f<string>(x)`. The name of a
        // function stands for that.)
        let is_function = match &callee.kind {
            ast::ExprKind::Ident(id) => {
                matches!(self.resolve_name(ctx, &id.name), Some(Binding::Func(_)))
            }
            _ => false,
        };
        if !type_args.is_empty() && !is_function {
            let (ty, _) = self.speculate(|c| c.check_expr(ctx, callee, None).ty);
            let generic = self.generic_function(ty);
            if let Some((class, g)) = generic.map(|(c, g)| (c, g.clone())) {
                let callee = self.check_expr(ctx, callee, None);
                return self.generic_method_call(ctx, callee, class, g, type_args, args, span);
            }
            if self.is_generic_function_type(ty) {
                let callee = self.check_expr(ctx, callee, None);
                let method = ast::CALL_METHOD;
                return self.generic_iface_call(ctx, callee, method, type_args, args, span);
            }
            if self.any_instances.contains(&ty) {
                return self.call(ctx, callee, &[], args, span);
            }
        }
        if let ast::ExprKind::Ident(name) = &callee.kind {
            // (A function with a `this` parameter: called without one.)
            if let Some(Binding::Func(id)) = self.resolve_name(ctx, &name.name) {
                if !passing_this && self.takes_this(id) {
                    let undefined = crate::types::destructure::name_expr("undefined", span);
                    let args = [&[undefined], args].concat();
                    self.passing_this = true;
                    return self.call(ctx, callee, type_args, &args, span);
                }
            }
            if let Some(e) = self.symbol_for_call(ctx, name, args, span) {
                return e;
            }
            if let Some(e) = self.assigned_literal(ctx, name, args, span) {
                return e;
            }
            if let Some(args) = self.assign_instances(ctx, name, args, span) {
                return self.call_with(ctx, callee, type_args, &args, span);
            }
            if let Some(e) = self.empty_conversion(ctx, name, args, span) {
                return e;
            }
            if let [arg] = args {
                if let Some(arg) = self.enum_as_dict(ctx, name, arg) {
                    return self.call(ctx, callee, type_args, &[arg], span);
                }
            }
            if let Some(Binding::Func(id)) = self.called_binding(ctx, &name.name) {
                if self.generic_overloads.contains_key(&id) {
                    return self.concrete_generic_overload_call(
                        ctx,
                        crate::types::overload::OverloadTarget::Direct,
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
        if let ast::ExprKind::Index {
            object,
            index,
            optional: false,
        } = &callee.kind
        {
            if let Some(call) = self.keyed_any_call(ctx, object, index, args, span) {
                return call;
            }
        }
        if let ast::ExprKind::Member {
            object, property, ..
        } = &callee.kind
        {
            // A function-valued field narrowed to its function type
            // (`if (o.f) o.f()` with an optional `f`), or a static one.
            if let Some((key @ NKey::Field(base, path), ty)) = &self.path_of(ctx, callee) {
                let is_static = matches!((base, &path[..]), (Base::Class(c), [name])
                    if !matches!(self.classes[*c].statics.get(name), Some(StaticMember::Method { .. })));
                let ty = self.narrowed(ctx, key).or(is_static.then_some(*ty));
                if ty.is_some_and(is_callable) {
                    if let Some(object) = self.receiver_of_field(ctx, callee, object) {
                        return self.narrowed_field_call(ctx, object, callee, args, span);
                    }
                    let value = self.check_expr(ctx, callee, None);
                    return self.call_value(ctx, value, args, span);
                }
            }
            return self.method_call(ctx, object, property, type_args, args, span);
        }
        let intrinsic_fn = match &callee.kind {
            ast::ExprKind::Ident(id) => crate::types::prelude::IntrinsicFn::from_name(&id.name),
            _ => None,
        };
        let typed_builtin = intrinsic_fn.is_some_and(|f| f.accepts_type_args());
        if let ast::ExprKind::Ident(name) = &callee.kind {
            let sigs = match self.called_binding(ctx, &name.name) {
                Some(Binding::Local { id, .. }) => ctx.local_overloads.get(&id).cloned(),
                Some(Binding::Captured(i)) => self.captured_overloads(ctx, i),
                _ => None,
            };
            if let Some(sigs) = sigs {
                let value = self.ident(ctx, name);
                return self
                    .overload_call_value(ctx, value, sigs, &name.name, type_args, args, span);
            }
        }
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
            let typed = self.typed_by_arguments(ctx, callee, args);
            let value = self.check_expr(ctx, typed.as_ref().unwrap_or(callee), None);
            return self.call_value(ctx, value, args, span);
        };
        match self.called_binding(ctx, &name.name) {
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
                crate::types::overload::OverloadTarget::Direct,
                id,
                &name.name,
                args,
                span,
            ),
            Some(Binding::Func(id)) => {
                self.settle_sig(id);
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
                self.call_host(id, args, sig.ret, span)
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
            // (`Intl.NumberFormat("en")`: a new one, as in JS.)
            Some(Binding::Class(id))
                if matches!(
                    &*name.name,
                    "Intl.NumberFormat" | "Intl.DateTimeFormat" | "Intl.Collator"
                ) && self.in_prelude(self.class_decl(id).name.span) =>
            {
                let new = ast::Expr {
                    kind: ast::ExprKind::New {
                        class: name.clone(),
                        type_args: Vec::new(),
                        args: args.to_vec(),
                    },
                    ..callee.clone()
                };
                self.check_expr(ctx, &new, None)
            }
            Some(Binding::Class(_)) => {
                self.error(
                    codes::NOT_CALLABLE,
                    format!("class `{}` must be called with `new`", name.name),
                    callee.span,
                );
                error_expr(span)
            }
            // (A variable around a local class.)
            None if self.captured_by_class(ctx, &name.name, span).is_some() => {
                let function = self.function_around_class(ctx, &name.name);
                let value = self.ident(ctx, name);
                match function.and_then(|f| f.overloads) {
                    Some(sigs) => {
                        self.overload_call_value(ctx, value, sigs, &name.name, &[], args, span)
                    }
                    None => self.call_value(ctx, value, args, span),
                }
            }
            None if intrinsic_fn.is_some() => {
                self.dispatch_intrinsic_fn(ctx, intrinsic_fn.unwrap(), type_args, args, span)
            }
            None => match self.global_var_named(ctx, name, false) {
                Some(f) => {
                    let f = self.check_expr(ctx, &f, None);
                    self.call_value(ctx, f, args, span)
                }
                None => self.builtin_call(ctx, name, args, span),
            },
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
        let spread;
        let mut stmts = Vec::new();
        let args = match self.spread_any(ctx, params.len(), args, &mut stmts) {
            Some(each) => {
                spread = each;
                &spread[..]
            }
            None => args,
        };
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
        // (The array given is evaluated after the arguments before it.)
        let at = self.spread_at(args);
        if let Some(x) = out.get_mut(at) {
            if !stmts.is_empty() {
                let value = std::mem::replace(x, error_expr(span));
                let (ty, span) = (value.ty, value.span);
                *x = seq(stmts, value, ty, span);
            }
        }
        out
    }

    /// `f(a, ...rest)` of an `any[]` for a function of `params` parameters:
    /// the arguments with an element for each parameter left, which `stmts`
    /// take from the array.
    fn spread_any(
        &mut self,
        ctx: &mut FnCtx,
        params: usize,
        args: &[ast::Expr],
        stmts: &mut Vec<hir::Stmt>,
    ) -> Option<Vec<ast::Expr>> {
        let (last, first) = args.split_last()?;
        let ast::ExprKind::Spread(array) = &last.kind else {
            return None;
        };
        let spread = |a: &ast::Expr| matches!(a.kind, ast::ExprKind::Spread(_));
        if first.len() >= params || first.iter().any(spread) {
            return None;
        }
        let (ty, _) = self.speculate(|c| c.check_expr(ctx, array, None).ty);
        if ty != Ty::Any && ty.elem() != Some(Ty::Any) {
            return None;
        }
        let list = self.spread_values_of_any(ctx, array, ty);
        let array = self.bind_temp(ctx, list, stmts);
        let e = |kind| ast::Expr {
            kind,
            span: last.span,
        };
        let element = |i: usize| {
            let index = ast::ExprKind::Number {
                value: i as f64,
                is_int: true,
            };
            let callee = ast::Ident::prelude(ARGUMENT_AT, last.span);
            e(ast::ExprKind::Call {
                callee: Box::new(e(ast::ExprKind::Ident(callee))),
                type_args: Vec::new(),
                args: vec![array.clone(), e(index)],
                optional: false,
            })
        };
        let each = (0..params - first.len()).map(element);
        Some(first.iter().cloned().chain(each).collect())
    }

    /// Where [`Self::spread_any`] made arguments of an array, if it did.
    fn spread_at(&self, args: &[ast::Expr]) -> usize {
        let made = |a: &ast::Expr| match &a.kind {
            ast::ExprKind::Call { callee, .. } => {
                matches!(&callee.kind, ast::ExprKind::Ident(id) if id.name.ends_with(ARGUMENT_AT))
            }
            _ => false,
        };
        args.iter().position(made).unwrap_or(args.len())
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
            // `Number(x)` of an object, an `any` / `unknown` or a union:
            // converted at run time by its kind (prelude `__toNumber`).
            (from, to)
                if (from.is_dynamic()
                    || from.is_union()
                    || from.is_nullish()
                    || from.is_reference() && !self.is_bigint(from))
                    && to.is_numeric() =>
            {
                let x = self.coerce(x, Ty::Unknown);
                let n = self.call_prelude_fn_hir(
                    crate::types::prelude::PreludeFn::NumberOf,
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
            return self.call_host(ctor, args, sig.ret, span);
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
        let this = ctx.static_this.filter(|_| class.name == ast::STATIC_THIS);
        let Some(mut c) = this.or_else(|| self.class_by_name(class)) else {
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
                    || crate::types::typeops::tuple_elems(probed_ty).is_some()
                    || self.spread_elem(probed_ty, args[0].span).is_some());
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
        // (`new this<T>(x)` in a static method called on a subclass, or on
        // `Box<number>`: of the types that one has.)
        } else if let Some(t) = type_args.first().filter(|_| this.is_none()) {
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
                crate::types::overload::OverloadTarget::New {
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
            let obj = match self.object_proto_call(ctx, obj, method, args, span) {
                Ok(e) => return e,
                Err(obj) => obj,
            };
            let what = format!("type `{}` has no method `{}`", obj.ty, method.name);
            self.error(codes::NO_PROPERTY, what, method.span);
            return self.failed_call(ctx, args, span);
        };
        self.check_access(ctx, m.access, m.owner, &method.name, method.span);
        if self.overloads.contains_key(&m.func) {
            return self.overload_call_with(
                ctx,
                crate::types::overload::OverloadTarget::Instance {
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

    /// What `super` names in a method, or a function in one: the base class,
    /// and `this` as its instance.
    pub(crate) fn super_object(
        &mut self,
        ctx: &mut FnCtx,
        span: Span,
    ) -> Option<(usize, hir::Expr)> {
        let this = ast::Expr {
            kind: ast::ExprKind::This,
            span,
        };
        let (mut this, _) = self.speculate(|c| c.check_expr(ctx, &this, None));
        let parent = self
            .class_index(this.ty)
            .and_then(|c| self.classes[c].parent);
        let Some(parent) = parent else {
            self.error(
                codes::SUPER,
                "`super` can only be used in methods of a derived class",
                span,
            );
            return None;
        };
        this.ty = self.classes[parent].ty;
        Some((parent, this))
    }

    /// The class `this` is in a static member, one of the object of a local
    /// class as well.
    /// What `name` is where it is called: of a function declaration with
    /// properties, the function.
    fn called_binding(&mut self, ctx: &mut FnCtx, name: &str) -> Option<Binding> {
        match self.resolve_name(ctx, name) {
            Some(Binding::Global { id, .. }) if self.expando_fns.contains_key(&id) => {
                self.module_get(&self.expando_fns[&id])
            }
            binding => binding,
        }
    }

    fn static_receiver_in(&self, ctx: &FnCtx) -> Option<usize> {
        match ctx.this_class {
            None => ctx.static_this,
            Some(c) => ctx.static_this.or_else(|| self.class_of_statics(c)),
        }
    }

    /// The base class `super` is in a static member.
    fn static_super(&mut self, ctx: &FnCtx, span: Span) -> Option<usize> {
        let scope = ctx.class_scope;
        let scope = scope.map(|c| self.class_of_statics(c).unwrap_or(c));
        let parent = scope.and_then(|c| self.classes[c].parent);
        if parent.is_none() {
            self.error(
                codes::SUPER,
                "`super` can only be used in methods of a derived class",
                span,
            );
        }
        parent
    }

    /// `super.property` in a static member called on class `this`.
    fn static_super_property(
        &mut self,
        ctx: &mut FnCtx,
        this: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let Some(parent) = self.static_super(ctx, span) else {
            return error_expr(span);
        };
        let getter = ast::Ident {
            name: crate::diagnostics::names::getter(&property.name),
            span: property.span,
        };
        if self.classes[parent].statics.contains_key(&getter.name) {
            return self.static_call_on(ctx, parent, this, &getter, &[], &[], span);
        }
        // (As a member of the base class, by name.)
        let outer = ctx.static_this.replace(parent);
        let e = |kind| ast::Expr { kind, span };
        let member = e(ast::ExprKind::Member {
            object: Box::new(e(ast::ExprKind::Ident(ast::Ident {
                name: ast::STATIC_THIS.into(),
                span,
            }))),
            property: property.clone(),
            optional: false,
        });
        let value = self.check_expr(ctx, &member, None);
        ctx.static_this = outer;
        value
    }

    /// `super.property`: the base class's getter called, or its method as a
    /// function.
    pub(crate) fn super_property(
        &mut self,
        ctx: &mut FnCtx,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        if let Some(this) = self.static_receiver_in(ctx) {
            return self.static_super_property(ctx, this, property, span);
        }
        let Some((parent, this)) = self.super_object(ctx, span) else {
            return error_expr(span);
        };
        if self.has_accessor(parent, &property.name) {
            let getter = ast::Ident {
                name: crate::diagnostics::names::getter(&property.name),
                span: property.span,
            };
            return self.super_method_call(ctx, &getter, &[], &[], span);
        }
        let method = self.classes[parent].method(&property.name).cloned();
        let Some(m) = method.filter(|m| !m.is_abstract) else {
            self.error(
                codes::NO_PROPERTY,
                format!(
                    "the base class has no method or accessor `{}`",
                    property.name
                ),
                property.span,
            );
            return error_expr(span);
        };
        self.check_access(ctx, m.access, m.owner, &property.name, property.span);
        self.super_method_value(this, &m, span)
    }

    fn super_method_call(
        &mut self,
        ctx: &mut FnCtx,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let Some(this) = self.static_receiver_in(ctx) {
            return match self.static_super(ctx, span) {
                Some(parent) => {
                    self.static_call_on(ctx, parent, this, method, type_args, args, span)
                }
                None => error_expr(span),
            };
        }
        let Some((parent, this)) = self.super_object(ctx, span) else {
            return error_expr(span);
        };
        let e = self.direct_method_call(ctx, parent, this, method, type_args, args, span);
        match ctx.this_class.or(ctx.class_scope) {
            Some(class) => self.as_receiver(class, parent, &method.name, e),
            None => e,
        }
    }

    /// Method `method` of class `parent` itself called on `this`, whatever
    /// the class of `this` overrides it with (`super.m()`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn direct_method_call(
        &mut self,
        ctx: &mut FnCtx,
        parent: usize,
        this: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let Some(g) = self.classes[parent]
            .generic_methods
            .iter()
            .find(|g| g.name == method.name && !g.is_static)
            .cloned()
        {
            // `super.m<T>()` calls the base implementation directly.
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
        if self.generic_overloads.contains_key(&m.func) {
            return self.concrete_generic_overload_call(
                ctx,
                crate::types::overload::OverloadTarget::Super { this },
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
                crate::types::overload::OverloadTarget::Super { this },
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
        self.static_call_on(ctx, class, class, method, type_args, args, span)
    }

    /// Static method `method` of `class` called with `receiver` as its
    /// `this` (another class for `super.m()`).
    #[allow(clippy::too_many_arguments)]
    fn static_call_on(
        &mut self,
        ctx: &mut FnCtx,
        class: usize,
        receiver: usize,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        // (The body of a function may be checked for the type it gives before
        // all classes are resolved.)
        self.is_unresolved(class);
        let outer = self.static_callee.replace(receiver);
        let call = self.static_method_call(ctx, class, receiver, method, type_args, args, span);
        self.static_callee = outer;
        call
    }

    #[allow(clippy::too_many_arguments)]
    fn static_method_call(
        &mut self,
        ctx: &mut FnCtx,
        class: usize,
        receiver: usize,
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
            let uses_this = self.class_decl(g.owner).methods[g.mi].static_this;
            let statics = self.class_decl(receiver).statics.as_ref();
            let object = statics.filter(|_| uses_this).map(|statics| {
                let object = crate::types::destructure::name_expr(&statics.object, span);
                self.check_expr(ctx, &object, None)
            });
            return self.generic_direct_call(ctx, object, g, type_args, args, span);
        }
        if let Some(StaticMember::Method {
            func,
            access,
            owner,
        }) = self.classes[class].statics.get(&method.name).copied()
        {
            let (func, object) = self.version_called(ctx, func, receiver, span);
            if self.generic_overloads.contains_key(&func) {
                self.check_access(ctx, access, owner, &method.name, method.span);
                return self.concrete_generic_overload_call(
                    ctx,
                    static_target(object),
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
            if let Some(e) = self.is_base_class(ctx, class, method, args, span) {
                return e;
            }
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
        let (func, object) = self.version_called(ctx, func, receiver, span);
        self.check_access(ctx, access, owner, &method.name, method.span);
        if self.overloads.contains_key(&func) {
            return self.overload_call_with(
                ctx,
                static_target(object),
                func,
                &method.name,
                args,
                span,
            );
        }
        let ret = self.method_ret(func, span);
        let (func, rest) = self.finish_call(ctx, &method.name, func, args, Vec::new(), span);
        let args = object.into_iter().chain(rest).collect();
        mk(ExprKind::Call { func, args }, ret, span)
    }

    /// The version of static method `func` called on class `receiver`, and
    /// the object it is called with: that of the static members of a local
    /// class.
    fn version_called(
        &mut self,
        ctx: &mut FnCtx,
        func: hir::FuncId,
        receiver: usize,
        span: Span,
    ) -> (hir::FuncId, Option<hir::Expr>) {
        let statics = self.class_decl(receiver).statics.as_ref();
        let Some(statics) = statics.filter(|_| self.uses_static_this(func)) else {
            return (self.static_version(func, receiver), None);
        };
        let object = crate::types::destructure::name_expr(&statics.object, span);
        let object = self.check_expr(ctx, &object, None);
        (self.static_version(func, receiver), Some(object))
    }

    /// The type arguments and checked arguments of a call of generic
    /// method `g`.
    fn generic_method_args(
        &mut self,
        ctx: &mut FnCtx,
        g: &crate::types::class::GenericMethod,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<(Vec<Ty>, Vec<Option<hir::Expr>>)> {
        let decl = self.class_decl(g.owner);
        let m = &decl.methods[g.mi];
        self.check_access(ctx, g.access, g.owner, &m.name.name, span);
        let sig = crate::types::generics::GenericSig {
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
    pub(crate) fn generic_method_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        g: crate::types::class::GenericMethod,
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
        g: crate::types::class::GenericMethod,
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
            crate::types::FuncSource::AbstractMethod { .. }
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

/// `arg` with its parameters that have no type of type `any`, when it is a
/// function expression.
fn with_any_params(arg: &ast::Expr) -> ast::Expr {
    let mut arg = arg.clone();
    if let ast::ExprKind::Lambda(lambda) = &mut arg.kind {
        for p in &mut lambda.params {
            if p.ty.is_none() && p.default.is_none() && !p.rest {
                p.ty = Some(ast::TypeExpr::Named(ast::Ident {
                    name: "any".into(),
                    span: p.span,
                }));
            }
        }
    }
    arg
}

/// How the static method called with `object` is (see
/// `Checker::version_called`).
fn static_target(object: Option<hir::Expr>) -> crate::types::overload::OverloadTarget<'static> {
    match object {
        Some(this) => crate::types::overload::OverloadTarget::Super { this },
        None => crate::types::overload::OverloadTarget::Direct,
    }
}
