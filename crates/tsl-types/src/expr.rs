//! Expression checking.

use tsl_diagnostics::{codes, Diagnostic, Severity, Span};
use tsl_hir::{self as hir, BinOp, CmpOp, Const, ExprKind, Lit, Place, Ty, TyKind, UnOp};
use tsl_syntax::ast;

use crate::{
    accessor::{getter, Write},
    class::StaticMember,
    destructure::e,
    narrow::{nullish_literal, NKey},
    Binding, Checker, FnCtx,
};

pub(crate) fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

pub(crate) fn error_expr(span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::Bool(false)), Ty::Error, span)
}

/// A numeric literal, possibly negated.
fn numeric_literal(e: &ast::Expr) -> Option<(f64, bool)> {
    match &e.kind {
        ast::ExprKind::Number { value, is_int } => Some((*value, *is_int)),
        ast::ExprKind::Unary {
            op: ast::UnaryOp::Neg,
            expr,
        } => numeric_literal(expr).map(|(v, i)| (-v, i)),
        _ => None,
    }
}

/// Whether `to` is `from` with literal types in place of their bases (also
/// as array elements): an `as` that only narrows literals.
fn literal_narrowing(from: Ty, to: Ty) -> bool {
    if from == to {
        return false;
    }
    if to.within(from) {
        return true;
    }
    match (from.elem(), to.elem()) {
        (Some(a), Some(b))
            if (from == Ty::array(a) && (to == Ty::array(b) || to == Ty::readonly_array(b)))
                || (from == Ty::readonly_array(a) && to == Ty::readonly_array(b)) =>
        {
            a == b || literal_narrowing(a, b)
        }
        _ => false,
    }
}

/// The strings the values of literal type `t` convert to (integers,
/// strings and booleans).
fn literal_texts(t: Ty) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for m in t.members() {
        let (_, values) = m.literals()?;
        for v in values {
            out.push(match v {
                hir::Lit::Str(s) => s,
                hir::Lit::Bool(b) => b.to_string(),
                hir::Lit::Num(bits) => {
                    let x = f64::from_bits(bits);
                    if x.fract() != 0.0 || x.abs() >= 1e15 {
                        return None;
                    }
                    format!("{}", x as i64)
                }
            });
        }
    }
    Some(out)
}

/// Whether an expected type has literal types (an expression checked for
/// it keeps its literal type).
pub(crate) fn wants_literal(expected: Option<Ty>) -> bool {
    expected.is_some_and(|t| t.members().iter().any(|m| m.is_literal()))
}

impl Checker<'_> {
    /// Checks `e` and converts it to `target`, reporting a mismatch.
    pub(crate) fn check_expr_coerce(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        target: Ty,
    ) -> hir::Expr {
        let x = self.check_expr_for(ctx, e, target);
        self.note_evolving_use(ctx, &x, target);
        let x = match self.adapt_fewer_params(ctx, x, target) {
            Ok(adapted) => return adapted,
            Err(x) => x,
        };
        let x = match self.convert_fresh_array(ctx, e, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        let x = match self.normalized_to_member(ctx, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        let x = match self.methods_as_fields(ctx, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        // An object literal constant that does not fit `target` is created
        // in `target`'s layout instead (`note_literal_layout`), before its
        // missing properties are read by name (`implicit_open`).
        if self.note_layouts == crate::NoteLayouts::ByName
            && matches!(e.kind, ast::ExprKind::Ident(_))
        {
            let opened = self.opened_ifaces.len();
            let (_, diags) = self.speculate(|c| {
                c.no_implicit_open = true;
                let r = c.coerce(x.clone(), target);
                c.no_implicit_open = false;
                r
            });
            let kept: Vec<Ty> = self
                .opened_ifaces
                .drain(opened..)
                .filter(|t| self.sticky_opened.contains(t))
                .collect();
            self.opened_ifaces.extend(kept);
            if diags
                .iter()
                .any(|d| d.severity == tsl_diagnostics::Severity::Error)
            {
                let layouts = self.found_layouts.len();
                self.note_literal_layout(ctx, e, target);
                if self.found_layouts.len() > layouts {
                    self.no_implicit_open = true;
                    let y = self.coerce(x, target);
                    self.no_implicit_open = false;
                    return y;
                }
            }
        }
        let mark = self.diags.len();
        let y = self.coerce(x, target);
        if self
            .diags
            .iter()
            .skip(mark)
            .any(|d| d.severity == tsl_diagnostics::Severity::Error)
        {
            self.note_literal_layout(ctx, e, target);
        }
        y
    }

    /// `<El ref={x} />` with `x` a variable or a field that does not hold a
    /// function: the element's props with `ref: (node) => { x = node; }`
    /// (as nsh's JSX, which gives the node to the variable; a function is
    /// passed as it is, called with the node).
    fn jsx_ref_assign(&mut self, ctx: &mut FnCtx, call: &ast::Expr) -> Option<ast::Expr> {
        let target = crate::closure::jsx_ref_target(call)?;
        let ast::ExprKind::Call {
            callee,
            args,
            type_args,
            optional,
        } = &call.kind
        else {
            return None;
        };
        let arg = &args[0];
        let ast::ExprKind::Object(props) = &arg.kind else {
            return None;
        };
        let i = props.iter().position(|(k, _)| k.name == "ref")?;
        let assignable = match &target.kind {
            ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name) {
                Some(
                    Binding::Local { mutable: true, .. } | Binding::Global { mutable: true, .. },
                ) => true,
                Some(Binding::Captured(c)) => ctx.captures[c as usize].mutable,
                _ => false,
            },
            _ => true,
        };
        if !assignable {
            return None;
        }
        let (t, _) = self.speculate(|c| c.check_expr(ctx, target, None).ty);
        if t == Ty::Error || t.is_dynamic() || t.members().iter().any(|m| self.callable_ty(*m)) {
            return None;
        }
        let span = target.span;
        let node = ast::Ident {
            name: "#node".into(),
            span,
        };
        let assign = ast::Expr {
            kind: ast::ExprKind::Assign {
                op: None,
                target: Box::new(target.clone()),
                value: Box::new(ast::Expr {
                    kind: ast::ExprKind::Ident(node.clone()),
                    span,
                }),
            },
            span,
        };
        let lambda = ast::Expr {
            kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
                name: None,
                params: vec![ast::Param {
                    name: node,
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: None,
                body: ast::LambdaBody::Block(ast::Block {
                    stmts: vec![ast::Stmt {
                        kind: ast::StmtKind::Expr(assign),
                        span,
                    }]
                    .into(),
                    span,
                }),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            })),
            span,
        };
        let mut props = props.clone();
        props[i].1 = lambda;
        Some(ast::Expr {
            kind: ast::ExprKind::Call {
                callee: callee.clone(),
                args: vec![ast::Expr {
                    kind: ast::ExprKind::Object(props),
                    span: arg.span,
                }],
                type_args: type_args.clone(),
                optional: *optional,
            },
            span: call.span,
        })
    }

    /// Whether values of type `t` can be called (functions, functions with
    /// properties).
    fn callable_ty(&mut self, t: Ty) -> bool {
        if t.signature().is_some() {
            return true;
        }
        if let Some(class) = self.class_index(t) {
            return self.classes[class].field(ast::CALL_MEMBER).is_some();
        }
        self.members_of(t)
            .is_some_and(|m| m.fields.iter().any(|f| f.0 == ast::CALL_MEMBER))
    }

    /// A value with methods (a class instance, an interface value, a
    /// `Signal<boolean>`) where an object type of function properties is
    /// expected (`{ set: (v: boolean) => void }`): a new object of its
    /// methods, bound (`{ set: x.set }`).
    fn methods_as_fields(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let want = target.non_null();
        let TyKind::Object(fields) = want.kind() else {
            return Err(x);
        };
        if fields.is_empty()
            || x.ty.is_nullable()
            || x.ty.is_union()
            || x.ty.is_dynamic()
            || matches!(x.ty.kind_ref(), TyKind::Object(_))
            || fields
                .iter()
                .any(|(_, t)| t.non_null().signature().is_none())
        {
            return Err(x);
        }
        if self.can_coerce_to(x.ty, target) {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x.clone(), &mut stmts);
        let props: Vec<(ast::Ident, ast::Expr)> = fields
            .iter()
            .map(|(n, _)| {
                let id = ast::Ident {
                    name: n.clone(),
                    span,
                };
                let read = ast::Expr {
                    kind: ast::ExprKind::Member {
                        object: Box::new(tmp.clone()),
                        property: id.clone(),
                        optional: false,
                    },
                    span,
                };
                (id, read)
            })
            .collect();
        let object = ast::Expr {
            kind: ast::ExprKind::Object(props),
            span,
        };
        let (value, d) = self.speculate(|c| c.check_expr_coerce(ctx, &object, want));
        if d.has_errors() {
            return Err(x);
        }
        let ty = value.ty;
        let value = mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        );
        Ok(self.coerce(value, target))
    }

    /// `x` converted to `target`, adapting function values (see
    /// `adapt_fewer_params`).
    pub(crate) fn coerce_value(&mut self, ctx: &mut FnCtx, x: hir::Expr, target: Ty) -> hir::Expr {
        self.note_evolving_use(ctx, &x, target);
        match self.adapt_fewer_params(ctx, x, target) {
            Ok(adapted) => adapted,
            Err(x) => self.coerce(x, target),
        }
    }

    /// A value of a normalized object type (`{ x: number | undefined; y:
    /// number | undefined }`, from `c ? { x: 1 } : { y: 2 }`) used as a
    /// union of object types it does not convert to (`{ x: number } | {
    /// y: number }`): the first member whose required properties the value
    /// has (not `undefined`) at run time, created from it, as TypeScript's
    /// union of the literals' types converts member by member.
    fn normalized_to_member(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let tsl_hir::TyKind::Object(have) = x.ty.kind() else {
            return Err(x);
        };
        if !target.is_union()
            || crate::typeops::tuple_elems(x.ty).is_some()
            || !have.iter().any(|(_, t)| t.has_member(Ty::Undefined))
            || self.can_coerce_to(x.ty, target)
        {
            return Err(x);
        }
        // (Members with the value's properties only, each required one of
        // them maybe present in the value.)
        let mut plans: Vec<(Ty, Vec<(String, bool)>)> = Vec::new();
        for m in target.members() {
            if !m.is_structural() || m.elem().is_some() || m.dict_value().is_some() {
                continue;
            }
            let Some(want) = self.fields_of(m) else {
                continue;
            };
            let Some(ms) = self.members_of(m) else {
                continue;
            };
            if !ms.methods.is_empty() || want.is_empty() {
                continue;
            }
            let mut props = Vec::new();
            let fits = want.iter().all(|(n, t)| {
                let required = !t.has_member(Ty::Undefined);
                match have.iter().find(|h| h.0 == *n) {
                    Some((_, h)) => {
                        let inner = if required { h.non_null() } else { *h };
                        props.push((n.clone(), required));
                        self.can_coerce_to(inner, *t)
                    }
                    None => !required,
                }
            });
            if fits && props.iter().any(|p| p.1) {
                plans.push((m, props));
            }
        }
        if plans.is_empty() {
            return Err(x);
        }
        let span = x.span;
        let ex = |kind| ast::Expr { kind, span };
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let read = |n: &str| {
            ex(ast::ExprKind::Member {
                object: Box::new(tmp.clone()),
                property: ast::Ident {
                    name: n.to_string(),
                    span,
                },
                optional: false,
            })
        };
        let undef = || {
            ex(ast::ExprKind::Ident(ast::Ident {
                name: "undefined".into(),
                span,
            }))
        };
        // The members' objects, the last one taken when no other is.
        let mut chain: Option<hir::Expr> = None;
        for (i, (m, props)) in plans.iter().enumerate().rev() {
            let object = ex(ast::ExprKind::Object(
                props
                    .iter()
                    .map(|(n, required)| {
                        let v = if *required {
                            ex(ast::ExprKind::NonNull(Box::new(read(n))))
                        } else {
                            read(n)
                        };
                        (
                            ast::Ident {
                                name: n.clone(),
                                span,
                            },
                            v,
                        )
                    })
                    .collect(),
            ));
            let built = self.check_expr_coerce(ctx, &object, *m);
            let built = self.coerce(built, target);
            chain = Some(match chain {
                None if i == plans.len() - 1 => built,
                None => built,
                Some(rest) => {
                    let test = props
                        .iter()
                        .filter(|p| p.1)
                        .map(|(n, _)| {
                            ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Ne,
                                lhs: Box::new(read(n)),
                                rhs: Box::new(undef()),
                            })
                        })
                        .reduce(|a, b| {
                            ex(ast::ExprKind::Logical {
                                op: ast::LogicalOp::And,
                                lhs: Box::new(a),
                                rhs: Box::new(b),
                            })
                        })
                        .expect("a required property");
                    let cond = self.check_cond(ctx, &test);
                    mk(
                        ExprKind::Cond {
                            cond: Box::new(cond),
                            then: Box::new(built),
                            else_: Box::new(rest),
                        },
                        target,
                        span,
                    )
                }
            });
        }
        Ok(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(chain.expect("a member")),
            },
            target,
            span,
        ))
    }

    /// [`Self::adapt_fewer_params`] with unions: a function for the one
    /// function member of union `target`, or a union `x` with one function
    /// member (`boolean | (() => boolean)` for `boolean | (() => boolean |
    /// undefined)`): the function adapted when the value is one, the
    /// other members as they are.
    fn adapt_union_function(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let fns = |t: Ty| -> Vec<Ty> {
            t.members()
                .into_iter()
                .filter(|m| m.signature().is_some())
                .collect()
        };
        let (fx, ft) = (fns(x.ty), fns(target));
        // A function with properties (`Signal<boolean>` for `boolean | (()
        // => boolean | undefined)`): its function, as the union's function.
        if let ([], [g]) = (&fx[..], &ft[..]) {
            if !x.ty.is_union() && !self.can_coerce_to(x.ty, target) {
                if let Some(f) = self.call_member(x.clone()) {
                    let g = *g;
                    let a = match self.adapt_fewer_params(ctx, f, g) {
                        Ok(a) | Err(a) => a,
                    };
                    return Ok(self.coerce(a, target));
                }
            }
            return Err(x);
        }
        let ([f], [g]) = (&fx[..], &ft[..]) else {
            return Err(x);
        };
        let (f, g) = (*f, *g);
        if f == g {
            return Err(x);
        }
        if !x.ty.is_union() {
            return match self.adapt_fewer_params(ctx, x, g) {
                Ok(a) => Ok(self.coerce(a, target)),
                Err(x) => Err(x),
            };
        }
        let (_, direct) = self.speculate(|c| c.coerce(x.clone(), target));
        if !direct.has_errors() {
            return Err(x);
        }
        let rest = Ty::union(x.ty.members().into_iter().filter(|m| *m != f));
        if !self.can_coerce_to(rest, target) {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let load = self.check_expr(ctx, &tmp, None);
        let test = self.null_compare(load.clone(), hir::TypeTest::Function, true, span);
        let fv = self.narrow_expr(load.clone(), f);
        let then = match self.adapt_fewer_params(ctx, fv, g) {
            Ok(a) => self.coerce(a, target),
            Err(fv) => self.coerce(fv, target),
        };
        let r = self.narrow_expr(load, rest);
        let else_ = self.coerce(r, target);
        Ok(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(then),
                        else_: Box::new(else_),
                    },
                    target,
                    span,
                )),
            },
            target,
            span,
        ))
    }

    /// A function value (maybe `undefined`) taking fewer parameters than
    /// the function type `target` expects (`onPress={props.onPress}` with
    /// `() => void` for `(e: PressEvent) => void`): a function taking them
    /// all and passing on the first ones (`undefined` stays `undefined`),
    /// as JavaScript allows.
    fn adapt_fewer_params(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        if target.non_null().is_union() || x.ty.non_null().is_union() {
            return self.adapt_union_function(ctx, x, target);
        }
        // A function with properties (a `Signal<string>` for `() =>
        // unknown`): its function adapted.
        let x = if x.ty.signature().is_none()
            && !x.ty.is_nullable()
            && target.non_null().signature().is_some()
        {
            match self.call_member(x.clone()) {
                Some(f) if f.ty.signature().is_some() && f.ty != target.non_null() => {
                    let (_, d) = self.speculate(|c| c.coerce(x.clone(), target));
                    if d.has_errors() {
                        f
                    } else {
                        return Err(x);
                    }
                }
                _ => x,
            }
        } else {
            x
        };
        let Some((want, want_ret)) = target.non_null().signature() else {
            return Err(x);
        };
        let Some((have, have_ret)) = x.ty.non_null().signature() else {
            return Err(x);
        };
        let nullable = x.ty.is_nullable();
        // A result converting to the expected one with another
        // representation (`boolean` for `boolean | undefined`): returned
        // converted.
        let converts = have_ret != want_ret
            && want_ret != Ty::Void
            && have_ret != Ty::Void
            && !self.same_repr_subtype(have_ret, want_ret)
            && self.can_coerce_to(have_ret, want_ret);
        // Parameters expected as `any` taking another type (`(n: number) =>
        // void` for `(v: any) => void`, as TypeScript allows): converted
        // (checked at run time).
        let from_any = have.len() <= want.len()
            && have.iter().zip(&want).any(|(h, w)| h != w)
            && have.iter().zip(&want).all(|(h, w)| h == w || *w == Ty::Any);
        // (With a result converted, parameters taking the expected ones
        // converted too: `(e: { locationX: number }) => boolean` for `(e:
        // Ev) => boolean | undefined`.)
        // (Fewer parameters taking wider types, `clearTimeout(id?: number)`
        // for `(value: number, key: number, set: Set<number>) => void`: the
        // arguments converted, as when called directly.)
        let contra = (converts || have.len() < want.len())
            && have.len() <= want.len()
            && have
                .iter()
                .zip(&want)
                .all(|(h, w)| h == w || self.can_coerce_to(*w, *h));
        if have.len() > want.len()
            || (have.len() == want.len() && !converts && !from_any)
            || x.ty.non_null().has_rest()
            || target.non_null().has_rest()
            || (have[..] != want[..have.len()] && !from_any && !contra)
            || !(have_ret == want_ret || want_ret == Ty::Void || converts)
            || (nullable && !target.is_nullable())
            || x.ty.non_null().is_union()
            || target.non_null().is_union()
        {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let callee = if nullable {
            ex(ast::ExprKind::NonNull(Box::new(tmp.clone())))
        } else {
            tmp.clone()
        };
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(callee),
            type_args: Vec::new(),
            args: (0..have.len())
                .map(|i| ex(ast::ExprKind::Ident(arg(i))))
                .collect(),
        });
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let lam = ex(ast::ExprKind::Lambda(Box::new(ast::Lambda {
            name: None,
            params: (0..want.len())
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        })));
        let adapter = if nullable {
            let undef = ex(ast::ExprKind::Ident(ast::Ident {
                name: "undefined".into(),
                span,
            }));
            ex(ast::ExprKind::Cond {
                cond: Box::new(ex(ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(tmp),
                    rhs: Box::new(undef.clone()),
                })),
                then: Box::new(undef),
                else_: Box::new(lam),
            })
        } else {
            lam
        };
        let value = self.check_expr(ctx, &adapter, Some(target));
        let value = self.coerce(value, target);
        let ty = value.ty;
        Ok(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
    }

    /// A new array (not a variable's or a property's: a call's result, a
    /// literal) whose elements convert to those of the array type `target`
    /// but are represented differently (object literals for `Touchdown[]`):
    /// a new array of the converted elements, as nothing else refers to
    /// the first one.
    fn convert_fresh_array(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        use ast::ExprKind as E;
        if matches!(
            e.kind,
            E::Ident(_) | E::Member { .. } | E::Index { .. } | E::This | E::Chain(_)
        ) {
            return Err(x);
        }
        let Some(from) = x.ty.elem().filter(|_| !x.ty.is_union()) else {
            return Err(x);
        };
        let arrays: Vec<Ty> = target
            .members()
            .into_iter()
            .filter(|m| m.elem().is_some())
            .collect();
        let [want] = arrays[..] else {
            return Err(x);
        };
        let to = want.elem().expect("an array");
        if from == to
            || x.ty.within(want)
            || !from.is_structural()
            || to.is_union()
            || !self.can_coerce_to(from, to)
        {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let item = ast::Ident {
            name: "#item".into(),
            span,
        };
        let map = ex(E::Call {
            optional: false,
            callee: Box::new(ex(E::Member {
                object: Box::new(tmp),
                property: ast::Ident {
                    name: "map".into(),
                    span,
                },
                optional: false,
            })),
            type_args: Vec::new(),
            args: vec![ex(E::Lambda(Box::new(ast::Lambda {
                name: None,
                params: vec![ast::Param {
                    name: item.clone(),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: None,
                body: ast::LambdaBody::Expr(Box::new(ex(E::Ident(item)))),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            })))],
        });
        let value = self.check_expr(ctx, &map, Some(want));
        let value = self.coerce(value, target);
        let ty = value.ty;
        Ok(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
    }

    /// Method `name` of `obj` as a function value: a closure calling it on
    /// `obj` (evaluated once), as `obj.name.bind(obj)`.
    #[allow(clippy::too_many_arguments)]
    fn bound_iface_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        name: &ast::Ident,
        params: Vec<Ty>,
        ret: Ty,
        rest: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, obj, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let n = params.len();
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(ex(ast::ExprKind::Member {
                object: Box::new(tmp),
                property: name.clone(),
                optional: false,
            })),
            type_args: Vec::new(),
            args: (0..n)
                .map(|i| {
                    let a = ex(ast::ExprKind::Ident(arg(i)));
                    if rest && i + 1 == n {
                        ex(ast::ExprKind::Spread(Box::new(a)))
                    } else {
                        a
                    }
                })
                .collect(),
        });
        let lam = ast::Lambda {
            name: None,
            params: (0..n)
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: rest && i + 1 == n,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body: ast::LambdaBody::Expr(Box::new(call)),
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(params), Some(ret));
        let ty = value.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// Checks `e` as a value of type `target` (not yet converted to it).
    pub(crate) fn check_expr_for(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        target: Ty,
    ) -> hir::Expr {
        if target.has_member(Ty::Undefined) || target.is_dynamic() {
            self.check_maybe_missing(ctx, e, Some(target))
        } else {
            self.check_expr(ctx, e, Some(target))
        }
    }

    /// Checks a condition and applies truthiness (design doc 1.5).
    pub(crate) fn check_cond(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> hir::Expr {
        // `a && b` / `a || b` as a condition: only its truthiness matters,
        // so the operands are tested as conditions (no operand value).
        if let ast::ExprKind::Logical { op, lhs, rhs } = &e.kind {
            if *op != ast::LogicalOp::Coalesce {
                return self.logical_cond(ctx, *op == ast::LogicalOp::And, lhs, rhs, e.span);
            }
        }
        let x = self.check_maybe_missing(ctx, e, None);
        self.truthy(x)
    }

    /// `a && b` / `a || b` as a boolean.
    fn logical_cond(
        &mut self,
        ctx: &mut FnCtx,
        and: bool,
        l: &ast::Expr,
        r: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let (t, f) = self.cond_facts(ctx, l);
        let lhs = self.check_cond(ctx, l);
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, if and { &t } else { &f });
        let rhs = self.check_cond(ctx, r);
        ctx.narrow = saved;
        logical_bool(and, lhs, rhs, span)
    }

    /// `a && b` / `a || b` as a value: one of the operands, as in
    /// JavaScript (`name || "anon"`). Boolean operands keep the boolean
    /// form; otherwise `(#t = a, truthy(#t) ? .. : ..)`, typed as the union
    /// of the right operand and the part of the left one that can be the
    /// result (its falsy members for `&&`, its non-null members for `||`).
    fn logical_value(
        &mut self,
        ctx: &mut FnCtx,
        and: bool,
        l: &ast::Expr,
        r: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let (t, f) = self.cond_facts(ctx, l);
        // (A literal type of the left operand is kept where one is
        // expected.)
        self.keep_literals = wants_literal(expected);
        let lhs = self.check_maybe_missing(ctx, l, None);
        self.keep_literals = false;
        if lhs.ty == Ty::Error {
            return error_expr(span);
        }
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, if and { &t } else { &f });
        let hint = expected.or_else(|| lhs.ty.non_null().is_value().then(|| lhs.ty.non_null()));
        let rhs = self.check_expr(ctx, r, hint);
        ctx.narrow = saved;
        if rhs.ty == Ty::Error {
            return error_expr(span);
        }
        // `x && f()` with `f` giving nothing: `undefined` once it ran (as in
        // JavaScript).
        let rhs = if rhs.ty == Ty::Void {
            mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(rhs)],
                    value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)),
                },
                Ty::Undefined,
                span,
            )
        } else {
            rhs
        };
        if lhs.ty == Ty::Bool && rhs.ty == Ty::Bool {
            return logical_bool(and, lhs, rhs, span);
        }
        // The left operand's type when it is the result.
        let kept = if and {
            self.falsy_part(lhs.ty)
        } else {
            lhs.ty.non_null()
        };
        if !and && self.falsy_part(lhs.ty) == Ty::Never {
            // `obj || x` with a non-null object: always `obj`.
            return lhs;
        }
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, lhs, &mut stmts);
        if kept == Ty::Never {
            // `obj && x` with a non-null object (or `null || x`): always `x`.
            let ty = rhs.ty;
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(rhs),
                },
                ty,
                span,
            );
        }
        let test = self.truthy(tmp.clone());
        let left = self.narrow_expr(tmp, kept);
        let (a, b, ty) = match self.unify_branches(left, rhs, span) {
            Some(v) => v,
            None => return error_expr(span),
        };
        let (then, else_) = if and { (b, a) } else { (a, b) };
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(then),
                        else_: Box::new(else_),
                    },
                    ty,
                    span,
                )),
            },
            ty,
            span,
        )
    }

    /// The members of `ty` that have falsy values (`null`, `undefined`,
    /// `false`, `0`, `""`, `0n`); objects are always truthy.
    fn falsy_part(&self, ty: Ty) -> Ty {
        if ty.is_dynamic() {
            return ty;
        }
        // (`boolean` gives `false`, and a literal type its falsy values, as
        // in TypeScript.)
        Ty::union(ty.members().into_iter().filter_map(|m| {
            if m == Ty::Bool {
                return Some(Ty::lit(hir::Lit::Bool(false)));
            }
            // (`string` gives `""`.)
            if m == Ty::Str {
                return Some(Ty::lit(hir::Lit::Str(String::new())));
            }
            if let Some((base, values)) = m.literals() {
                let falsy: Vec<hir::Lit> = values
                    .into_iter()
                    .filter(crate::narrow::lit_falsy)
                    .collect();
                return (!falsy.is_empty()).then(|| Ty::literal(base, falsy));
            }
            (m.is_nullish()
                || m == Ty::Str
                || m.is_numeric()
                || m.is_dynamic()
                || self.is_bigint(m))
            .then_some(m)
        }))
    }

    pub(crate) fn truthy(&mut self, e: hir::Expr) -> hir::Expr {
        match e.ty {
            Ty::Bool | Ty::Error => e,
            // (Unreachable code: see `coerce`.)
            Ty::Never => {
                let span = e.span;
                mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(e)],
                        value: Box::new(mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span)),
                    },
                    Ty::Bool,
                    span,
                )
            }
            t if t.is_numeric() || t == Ty::Str || t.is_reference() => {
                let span = e.span;
                mk(ExprKind::Convert(Box::new(e)), Ty::Bool, span)
            }
            // A literal type (`true` read from a `Record<string, true>`,
            // which may be `undefined`): as its base.
            t if t.repr() != t => {
                let mut e = e;
                e.ty = t.repr();
                self.truthy(e)
            }
            t => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{t}` cannot be used as a condition"),
                    e.span,
                );
                error_expr(e.span)
            }
        }
    }

    /// Applies an implicit conversion to `target`, or reports a mismatch.
    pub(crate) fn coerce(&mut self, e: hir::Expr, target: Ty) -> hir::Expr {
        if e.ty == target || e.ty == Ty::Error || target == Ty::Error {
            return e;
        }
        // `any` as `void` / `undefined` (assignable to everything, as in
        // TypeScript): the value dropped (`resolve(v)` of a
        // `Promise<void>`).
        if e.ty == Ty::Any && (target == Ty::Void || target == Ty::Undefined) {
            return self.narrow_checked(e, Ty::Void);
        }
        // (A union with a recursive alias among its members: as the union
        // of their members, the value then of the type as written.)
        let flat = target.flat();
        if flat != target {
            let mut y = self.coerce(e, flat);
            if y.ty == flat {
                y.ty = target;
            }
            return y;
        }
        // A promise of another type argument, one of them `unknown` or `any`
        // (`Promise<any>` as `Promise<string[]>` and back, as in
        // TypeScript), or an `unknown` / `any` value as a promise (one of
        // any type argument): a promise settled as it is, its value checked.
        if let Some(to) = self.promise_elem(target) {
            let retype = match self.promise_elem(e.ty) {
                Some(from) => from != to && (from.is_dynamic() || to.is_dynamic()),
                None => e.ty.is_dynamic(),
            };
            if retype {
                let span = e.span;
                let promise = crate::prelude::PreludeClass::Promise;
                let x = self.call_prelude_static_hir(promise, "retype", &[to], vec![e], span);
                return self.coerce(x, target);
            }
        }
        // (A value of such a union whose members are the target's, `Nodes
        // | undefined` for `Nodes`, `Nodes` itself holding `undefined`.)
        if e.ty.is_union() {
            let sf = e.ty.flat();
            let (a, b) = (sf.members(), target.members());
            if sf != e.ty && a.iter().all(|m| b.contains(m)) && b.iter().all(|m| a.contains(m)) {
                let mut e = e;
                e.ty = target;
                return e;
            }
        }
        // A value of an interface extending a class (`interface Buffer
        // extends Uint8Array`) as that class or one of its bases: checked to
        // be an instance (TypeScript, structural, does not check).
        if let Some(base) = self
            .iface_index(e.ty)
            .and_then(|i| self.ifaces[i].class_base)
        {
            let class_ty = target.members().into_iter().find(|m| {
                self.class_index(*m)
                    .is_some_and(|c| self.is_subclass(base, c))
            });
            if let Some(ct) = class_ty {
                self.register_cast_target(ct);
                let span = e.span;
                let x = mk(ExprKind::CheckedCast(Box::new(e)), ct, span);
                return self.coerce(x, target);
            }
        }
        // (Arrays of such unions, `readonly (MenuItem | null)[]` for the
        // array of `MenuItem`'s members and `null`: the same type.)
        if let (Some(a), Some(b)) = (e.ty.elem(), target.elem()) {
            let (fa, fb) = (a.flat(), b.flat());
            let (ma, mb) = (fa.members(), fb.members());
            if a != b
                && (fa != a || fb != b)
                && e.ty.is_readonly_array() == target.is_readonly_array()
                && e.ty.tuple_array().is_none()
                && ma.iter().all(|m| mb.contains(m))
                && mb.iter().all(|m| ma.contains(m))
            {
                let mut e = e;
                e.ty = target;
                return e;
            }
        }
        // A literal type is its base (the same representation).
        if e.ty.lit_within(target) {
            let mut e = e;
            e.ty = target;
            return e;
        }
        let mut e = e;
        if e.ty.is_literal() && !target.is_literal() && !target.is_union() {
            e.ty = e.ty.repr();
            if e.ty == target {
                return e;
            }
        }
        // A `number` of user code where the prelude or an extension takes an
        // integer (`xs.slice(n)`, `bytes[i] = v`): converted as JavaScript
        // does (user code has only `number`, design doc 1.3).
        if is_internal_numeric(target) && e.ty == Ty::F64 && !self.in_prelude(e.span) {
            let span = e.span;
            return mk(ExprKind::Convert(Box::new(e)), target, span);
        }
        // A function whose result is a subtype of the expected one with the
        // same representation (`() => Promise<void>` as `() => void |
        // Promise<void>`), or any function where one returning `void` is
        // expected (its result is not used, as in TypeScript), and whose
        // parameters are supertypes of the expected ones with the same
        // representation (parameters are contravariant, as in TypeScript:
        // `(e: { offset: { y: number } }) => void` as `(e: ScrollEvent) =>
        // void`): the same function. (Also as such a member of a union:
        // `(() => void) | undefined`.)
        // (A function that may be `undefined` likewise.)
        let fty = e.ty.non_null();
        if fty.signature().is_some() {
            let members = if target.signature().is_some() {
                vec![target]
            } else if target.is_union() {
                target.members()
            } else {
                Vec::new()
            };
            for m in members {
                let mut opened = Vec::new();
                if !self.fn_retypes(fty, m, &mut opened) {
                    continue;
                }
                let m = if fty == e.ty {
                    m
                } else {
                    let t = Ty::union([m, e.ty.nullish_part()]);
                    if !self.same_repr_subtype(t, target) {
                        continue;
                    }
                    t
                };
                if !opened.is_empty() {
                    self.perf(
                        codes::PERF_OPEN_IFACE,
                        format!(
                            "`{}` used as `{}`: the properties of its parameters are read by name at run time",
                            e.ty, m
                        ),
                        e.span,
                        "give the parameters the types the function is called with",
                    );
                }
                e.ty = m;
                return if m == target {
                    e
                } else {
                    self.coerce(e, target)
                };
            }
        }
        // An instance of a generic class as an instance of the same class
        // with type arguments of the same representation that its literal
        // types are within (`Promise<"granted" | "denied">` as
        // `Promise<string>`, as TypeScript allows): the same object (its
        // layout is the same).
        if let (Some(a), Some(b)) = (self.class_index(e.ty), self.class_index(target)) {
            let (ca, cb) = (&self.classes[a], &self.classes[b]);
            if a != b
                && ca.template.is_some()
                && ca.template == cb.template
                && ca.type_args.len() == cb.type_args.len()
                && ca
                    .type_args
                    .iter()
                    .zip(&cb.type_args)
                    .all(|((_, x), (_, y))| x == y || x.lit_within(*y))
            {
                let mut e = e;
                e.ty = target;
                return e;
            }
        }
        // An optional callback as one of another function type
        // (`(() => void) | undefined` as `((e: PressEvent) => void) |
        // undefined`): through a function adapting the function member.
        if let Some(f) = self.optional_callback_adapter(e.ty, target) {
            let span = e.span;
            return mk(
                ExprKind::Call {
                    func: f,
                    args: vec![e],
                },
                target,
                span,
            );
        }
        // A function taking fewer parameters (`(i: number) => string` as
        // `(value: number, index: number) => string | null`, as in
        // TypeScript): a function calling it with the first arguments.
        let callable = e.ty.signature().is_some().then(|| e.clone());
        if let Some(f) = callable {
            let members = if target.signature().is_some() {
                vec![target]
            } else {
                target.members()
            };
            for m in members {
                if let Some(w) = self
                    .fewer_params_adapter(&f, m)
                    .or_else(|| self.dynamic_params_adapter(&f, m))
                    .or_else(|| self.rest_any_adapter(&f, m))
                    .or_else(|| self.spread_rest_any_adapter(&f, m))
                    .or_else(|| self.widened_return_adapter(&f, m))
                {
                    return if m == target {
                        w
                    } else {
                        self.coerce(w, target)
                    };
                }
            }
        }
        // An array, or a tuple stored as an array (see `Ty::tuple_array`),
        // as an array of supertypes of its elements (also a member of a
        // union): the same array (a change through either is seen through
        // the other, as in JavaScript); see `array_view`.
        // (`E[] | null` as `T[] | null`: the array as such, `null` as it is.)
        let nullish = (e.ty.is_nullable()
            && e.ty.non_null() != Ty::Never
            && !e.ty.non_null().is_union()
            && e.ty
                .nullish_part()
                .members()
                .iter()
                .all(|m| target.members().contains(m)))
        .then(|| e.ty.nullish_part());
        let view_from = if nullish.is_some() {
            e.ty.non_null()
        } else {
            e.ty
        };
        if let Some((arr, opened)) = self.array_view(view_from, target) {
            let span = e.span;
            // (The array type of the values, for the itables of `arr`'s
            // interfaces.)
            let own = match view_from.tuple_fields() {
                Some(es) if es.iter().all(|&x| x == es[0]) => Ty::array(es[0]),
                Some(_) => view_from.tuple_array().expect("tuple stored as an array"),
                None => view_from,
            };
            self.note_array_upcast(own, arr);
            if !opened.is_empty() {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "the elements of `{}` used as `{}`: their properties are read by name at run time",
                        e.ty,
                        arr.elem().expect("array type")
                    ),
                    span,
                    "build the elements with all of their properties",
                );
                for t in opened {
                    if !self.opened_ifaces.contains(&t) {
                        self.opened_ifaces.push(t);
                    }
                }
            }
            let ty = nullish.map_or(arr, |n| Ty::union([arr, n]));
            let e = mk(
                ExprKind::Seq {
                    stmts: Vec::new(),
                    value: Box::new(e),
                },
                ty,
                span,
            );
            return self.coerce(e, target);
        }
        // A value of an object type as a dictionary (`{ a: string }` for
        // `Record<string, string> | null`): a copy (TypeScript's implicit
        // index signature of object types).
        if let Some(d) = Self::dict_member(target) {
            if matches!(e.ty.kind_ref(), hir::TyKind::Object(_)) {
                if let Some(x) = self.dict_copy(&e, d) {
                    return self.coerce(x, target);
                }
            }
        }
        // A function with properties as a function: its function.
        if target.non_null().signature().is_some() && e.ty.signature().is_none() {
            if let Some(f) = self.call_member(e.clone()) {
                return self.coerce(f, target);
            }
        }
        // A value of type `never` (in unreachable code, e.g. a parameter of
        // a generic function narrowed by `typeof` to no member) where a
        // value of a concrete type is expected: evaluated, then a
        // placeholder of that type.
        // (Of a union, a placeholder of its first member: the result of a
        // call of ambient overloads, whose implementation returns `never`.)
        if e.ty == Ty::Never {
            if target.is_dynamic() || target == Ty::Void || target == Ty::Never {
                return e;
            }
            let span = e.span;
            let value = if target.is_union() {
                let first = target.members()[0];
                self.coerce(crate::zero_value(first, span), target)
            } else {
                crate::zero_value(target, span)
            };
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(e)],
                    value: Box::new(value),
                },
                target,
                span,
            );
        }
        // A `void` result where `undefined` is expected (e.g.
        // `Promise<void>` holds `undefined`, so `T | Promise<T>` of it is
        // `undefined | Promise<undefined>`): evaluated, then `undefined`.
        if e.ty == Ty::Void && target.has_member(Ty::Undefined) {
            let span = e.span;
            let undef = mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(e)],
                    value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)),
                },
                Ty::Undefined,
                span,
            );
            return if target == Ty::Undefined {
                undef
            } else {
                self.coerce(undef, target)
            };
        }
        // `TemplateStringsArray` implicitly coerces to `string[]` and
        // `readonly string[]` (its cooked strings array) so
        // `function tag(strings: readonly string[], ...)` works.
        if (target == Ty::array(Ty::Str) || target == Ty::readonly_array(Ty::Str))
            && self.is_template_strings_array(e.ty)
        {
            let arr = self.template_strings_as_array(e);
            return self.coerce(arr, target);
        }
        if target == Ty::AnyObject && e.ty != Ty::AnyObject && !self.is_non_primitive(e.ty) {
            // `object` takes objects, arrays and functions only.
            if e.ty != Ty::Error {
                let help = if e.ty.is_dynamic() {
                    "narrow the value first, e.g. with `instanceof` or `Array.isArray`"
                } else {
                    "primitives, `null` and `undefined` are not objects"
                };
                self.diags.push(
                    Diagnostic::error(
                        codes::TYPE_MISMATCH,
                        format!("expected `object`, found `{}`", e.ty),
                    )
                    .with_span(e.span)
                    .with_help(help),
                );
            }
            return error_expr(e.span);
        }
        if target.is_dynamic() {
            // A function called through `any` gets `any` arguments, which
            // convert to its parameters' types: their objects may be
            // dynamic ones (`JSON.parse`'s), read by name.
            // (Also a member of a union: an optional callback.)
            for m in e.ty.members() {
                if let Some((params, _)) = m.signature() {
                    for p in params {
                        self.open_dynamic_target(p, &mut Vec::new());
                    }
                }
            }
            // Any value becomes `any` / `unknown`; primitives are boxed.
            if e.ty.is_dynamic() || e.ty.is_reference() {
                // Same representation; wrapped so that the expression keeps
                // its own type (array literals need their element type).
                let span = e.span;
                return mk(
                    ExprKind::Seq {
                        stmts: Vec::new(),
                        value: Box::new(e),
                    },
                    target,
                    span,
                );
            }
            let span = e.span;
            if e.ty == Ty::Void {
                // (`undefined` once it ran, as TypeScript lets `void` be
                // `unknown`: `onSelect: () => sig.set(v)` for `() => unknown`.)
                let undef = mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(e)],
                        value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)),
                    },
                    Ty::Undefined,
                    span,
                );
                return self.coerce(undef, target);
            }
            return mk(ExprKind::BoxValue(Box::new(e)), target, span);
        }
        if e.ty.is_dynamic() {
            return self.cast_dynamic(e, target);
        }
        if target.is_union() || target.is_nullish() {
            // A union whose members are members of `target` or references
            // to subtypes of its reference members (`VS | IS | undefined`
            // for `VS | undefined`, `IS` extending `VS`): as it is, the
            // representation being the same.
            return match self.coerce_to_union(e, target) {
                Ok(e) => e,
                Err(e) => {
                    // An object as the object type of `S | undefined`.
                    let rest: Vec<Ty> = target
                        .members()
                        .into_iter()
                        .filter(|m| !m.is_nullish())
                        .collect();
                    // (Or of an object type among the members.)
                    // A nullable value whose `null` / `undefined` the target
                    // has: its other part so (references either way).
                    let mut e = e;
                    let nullish = e.ty.nullish_part();
                    let nullish_ok = !e.ty.is_nullable()
                        || nullish
                            .members()
                            .iter()
                            .all(|m| target.members().contains(m));
                    if nullish_ok && (target.is_nullable() || rest.len() > 1) {
                        let full = e.ty;
                        e.ty = full.non_null();
                        // (A `readonly` array among them for an array: its
                        // elements read as the target's, see `open_fit`.)
                        let array = e.ty.non_null().elem().is_some();
                        let rest: Vec<Ty> = rest
                            .into_iter()
                            .filter(|s| s.is_structural() || (array && s.is_readonly_array()))
                            .collect();
                        // (One it converts to, its absent optional
                        // properties read by name, see `conversion_mismatch`.)
                        if !e.ty.is_union() {
                            let fits: Vec<Ty> = rest
                                .iter()
                                .copied()
                                .filter(|&s| {
                                    s.is_structural()
                                        && self.conversion_mismatch(e.ty, s) == Some(None)
                                })
                                .collect();
                            if let [s] = fits[..] {
                                let mut x = self.coerce(e, s);
                                if full.is_nullable() {
                                    x.ty = Ty::union([s, nullish]);
                                }
                                return self.coerce(x, target);
                            }
                        }
                        for s in rest {
                            match self.implicit_open(e, s) {
                                Ok(mut e) => {
                                    if full.is_nullable() {
                                        e.ty = Ty::union([s, nullish]);
                                    }
                                    return self.coerce(e, target);
                                }
                                Err(back) => e = back,
                            }
                        }
                        e.ty = full;
                    }
                    // A function as the one function type among the
                    // members (`() => object` for `IS | (() => IS) |
                    // undefined`), converted to it; a function with
                    // properties (`Signal<T>`) by its function (`#call`).
                    let callable = if e.ty.signature().is_some() {
                        Some(e.clone())
                    } else if !e.ty.is_union() && e.ty.is_structural() {
                        self.call_member(e.clone())
                            .filter(|f| f.ty.signature().is_some())
                    } else {
                        None
                    };
                    if let Some(fe) = callable {
                        let fns: Vec<Ty> = target
                            .members()
                            .into_iter()
                            .filter(|m| m.signature().is_some())
                            .collect();
                        if let [f] = fns[..] {
                            if self.can_coerce_to(fe.ty, f) {
                                let x = self.coerce(fe, f);
                                return self.coerce(x, target);
                            }
                        }
                    }
                    // (A union with such an object among its members.)
                    if e.ty.is_union() {
                        match self.implicit_open(e, target) {
                            Ok(e) => return e,
                            Err(back) => e = back,
                        }
                    }
                    self.diags.push(
                        Diagnostic::error(
                            codes::TYPE_MISMATCH,
                            format!("expected `{target}`, found `{}`", e.ty),
                        )
                        .with_span(e.span),
                    );
                    error_expr(e.span)
                }
            };
        }
        if e.ty.is_union()
            && e.ty.members().iter().all(|m| {
                m.is_reference()
                    && !m.is_nullish()
                    && (*m == target
                        || self.upcasts_to(*m, target)
                        || (target.is_structural()
                            && self.conversion_mismatch(*m, target) == Some(None)))
            })
        {
            // References to subclasses of `target`, or values of an
            // interface `target` (in a union, references are not boxed: the
            // representation is the same).
            for m in e.ty.members() {
                if crate::proto::is_builtin_impl(m) {
                    self.note_builtin_impl(m, target, e.span);
                }
                self.note_array_upcast(m, target);
            }
            let mut e = e;
            e.ty = target;
            return e;
        }
        if e.ty.is_union() || e.ty.is_nullish() {
            let e = match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            };
            self.union_mismatch(&e, target);
            return error_expr(e.span);
        }
        if e.ty.widens_to(target) {
            let span = e.span;
            return mk(ExprKind::Convert(Box::new(e)), target, span);
        }
        if self.upcasts_to(e.ty, target) {
            // A subclass reference is a valid base class reference.
            self.note_array_upcast(e.ty, target);
            let mut e = e;
            e.ty = target;
            return e;
        }
        if let Some(mismatch) = self.conversion_mismatch(e.ty, target) {
            match mismatch {
                None => {
                    // Object references are used as they are; member access
                    // goes through itables (built-in values get theirs when
                    // converted).
                    if crate::proto::is_builtin_impl(e.ty) {
                        self.note_builtin_impl(e.ty, target, e.span);
                        // (Kept as an expression of its own type: array
                        // literals are built from it.)
                        let span = e.span;
                        return mk(ExprKind::Convert(Box::new(e)), target, span);
                    }
                    let mut e = e;
                    e.ty = target;
                    return e;
                }
                Some(reason) => {
                    let e = match self.implicit_open(e, target) {
                        Ok(e) => return e,
                        Err(e) => e,
                    };
                    self.diags.push(
                        Diagnostic::error(
                            codes::TYPE_MISMATCH,
                            format!("expected `{target}`, found `{}`", e.ty),
                        )
                        .with_span(e.span)
                        .with_note(reason),
                    );
                    return error_expr(e.span);
                }
            }
        }
        // An array of objects lacking optional properties as a `readonly`
        // array of the object type (see `open_fit`).
        let e = if target.non_null().is_readonly_array() && e.ty.elem().is_some() {
            match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            }
        } else {
            e
        };
        // (A function returning an error's type: that error is reported.)
        if e.ty.signature().is_some_and(|(_, r)| r == Ty::Error) {
            return error_expr(e.span);
        }
        let mut d = Diagnostic::error(
            codes::TYPE_MISMATCH,
            format!("expected `{target}`, found `{}`", e.ty),
        )
        .with_span(e.span);
        if e.ty.is_numeric() && target.is_numeric() && !e.ty.is_literal() && !target.is_literal() {
            let conv = match target {
                Ty::F64 => "f64".to_string(),
                t => t.name(),
            };
            d = d.with_help(format!(
                "`{}` does not convert to `{target}` without loss; convert explicitly with \
                 `{conv}(...)`",
                e.ty
            ));
        }
        if crate::typeops::tuple_elems(e.ty).is_some_and(|es| !es.is_empty()) {
            if let Some(te) = target.non_null().elem() {
                d = d.with_help(if e.ty.tuple_array().is_some() {
                    format!(
                        "a tuple used as an array is the same array: its elements must be values of \
                         `{te}` with the same representation; copy it into an array with `[...t]`"
                    )
                } else {
                    "a tuple of elements of different representations is a fixed-length struct, \
                     not an array; copy it into one with `[...t]`"
                        .to_string()
                });
            }
        }
        if let (Some(fe), Some(te)) = (e.ty.elem(), target.elem()) {
            if e.ty.is_readonly_array() && !target.is_readonly_array() {
                d = d.with_help("a `readonly` array cannot be changed; copy it with `[...a]`");
            } else if fe != te && self.same_repr_subtype(fe, te) {
                d = d.with_help(format!(
                    "an array of `{te}` could be given other `{te}` values; take a `readonly {te}[]` if it is only read"
                ));
            }
        }
        self.diags.push(d);
        error_expr(e.span)
    }

    /// `String(e)` in concatenation and template strings.
    pub(crate) fn stringify(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
        if self.is_bigint(e.ty) {
            let span = e.span;
            let undef = mk(
                ExprKind::Const(hir::Const::Undefined),
                Ty::union([Ty::F64, Ty::Undefined]),
                span,
            );
            return self.bigint_call("toString", vec![e, undef], span);
        }
        // An instance of a class with `toString()` (or `[Symbol.toStringTag]`):
        if let Some(c) = self.class_index(e.ty) {
            if self.classes[c].method("toString").is_some() {
                let span = e.span;
                let name = ast::Ident {
                    name: "toString".into(),
                    span,
                };
                let call = self.instance_call(ctx, e, c, &name, &[], span);
                if call.ty == Ty::Str || call.ty == Ty::Error {
                    return call;
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("`toString()` returns `{}`, not `string`", call.ty),
                    span,
                );
                return error_expr(span);
            }
            if self.classes[c].field("@@toStringTag").is_some()
                || self.classes[c].method("get#@@toStringTag").is_some()
            {
                let span = e.span;
                let prop = ast::Ident {
                    name: "@@toStringTag".into(),
                    span,
                };
                let tag = self.field_read(ctx, e, c, &prop, span);
                let tag_str = self.stringify(ctx, tag);
                let prefix = mk(
                    ExprKind::Const(Const::Str("[object ".into())),
                    Ty::Str,
                    span,
                );
                let suffix = mk(ExprKind::Const(Const::Str("]".into())), Ty::Str, span);
                return mk(
                    ExprKind::Concat(vec![prefix, tag_str, suffix]),
                    Ty::Str,
                    span,
                );
            }
        }
        // A tuple: its elements joined with `,` (`null` / `undefined` as
        // empty strings), as for arrays.
        if let Some(elems) = crate::typeops::tuple_elems(e.ty) {
            let span = e.span;
            let mut stmts = Vec::new();
            let t = self.bind_temp(ctx, e, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let mut out: Option<hir::Expr> = None;
            for (i, ty) in elems.iter().enumerate() {
                let mut item = ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(crate::destructure::number(i, span)),
                    optional: false,
                });
                if ty.is_nullable() {
                    item = ex(ast::ExprKind::Logical {
                        op: ast::LogicalOp::Coalesce,
                        lhs: Box::new(item),
                        rhs: Box::new(ex(ast::ExprKind::Str(String::new()))),
                    });
                }
                let x = self.check_expr(ctx, &item, None);
                let x = self.stringify(ctx, x);
                out = Some(match out {
                    None => x,
                    Some(acc) => {
                        let comma = mk(ExprKind::Const(Const::Str(",".into())), Ty::Str, span);
                        mk(ExprKind::Concat(vec![acc, comma, x]), Ty::Str, span)
                    }
                });
            }
            let value = out
                .unwrap_or_else(|| mk(ExprKind::Const(Const::Str(String::new())), Ty::Str, span));
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                Ty::Str,
                span,
            );
        }
        // An array: its prototype's `toString()` (the elements' strings,
        // each converted by its static type, joined with `,`).
        let e = if e.ty.elem().is_some() && !e.ty.is_union() {
            let span = e.span;
            let name = ast::Ident {
                name: "toString".into(),
                span,
            };
            match self.proto_call(ctx, e, &name, &[], &[], span) {
                Ok(call) => return call,
                Err(e) => e,
            }
        } else {
            e
        };
        // Arrays (their elements joined with `,`) and other objects
        // (`[object Object]`): formatted at run time as union values.
        if e.ty.elem().is_some()
            || crate::typeops::tuple_elems(e.ty).is_some()
            || (e.ty.is_reference()
                && e.ty.signature().is_none()
                && e.ty != Ty::Str
                && !e.ty.is_dynamic()
                && !e.ty.is_union()
                && !e.ty.is_nullish()
                && e.ty != Ty::Unknown)
        {
            let span = e.span;
            let t = e.ty;
            let u = self.coerce(e, Ty::union([t, Ty::Undefined]));
            return mk(ExprKind::Convert(Box::new(u)), Ty::Str, span);
        }
        // A value of any type: its `toString()` if it is an object with one
        // (tested at run time through the interface `{ toString(): string }`),
        // otherwise formatted as a union value.
        if e.ty == Ty::Unknown || e.ty == Ty::AnyObject || e.ty.is_dynamic() {
            return self.dynamic_to_string(ctx, e);
        }
        match e.ty {
            Ty::Str | Ty::Error | Ty::Never => e,
            t if t.is_numeric()
                || t == Ty::Bool
                || t.is_union()
                || t.is_nullish()
                || t.is_dynamic() =>
            {
                let span = e.span;
                mk(ExprKind::Convert(Box::new(e)), Ty::Str, span)
            }
            t => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{t}` cannot be converted to a string"),
                    e.span,
                );
                error_expr(e.span)
            }
        }
    }

    /// `String(e)` of a value of type `unknown` / `object` / `any`: calls
    /// its `toString()` when it has an itable for `{ toString(): string }`
    /// (class instances with such a method), otherwise formats it as a
    /// union value.
    fn dynamic_to_string(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
        let span = e.span;
        let sig = ast::MemberSig::Method {
            name: ast::Ident {
                name: "toString".into(),
                span,
            },
            type_params: Vec::new(),
            params: Vec::new(),
            ret: ast::TypeExpr::Named(ast::Ident {
                name: "string".into(),
                span,
            }),
        };
        let iface = self.object_type(&[sig], span);
        let id = self.iface_id(iface);
        let mut stmts = Vec::new();
        let t = self.bind_temp(ctx, e, &mut stmts);
        let v = self.check_expr(ctx, &t, None);
        let test = mk(
            ExprKind::TypeTest {
                expr: Box::new(v.clone()),
                test: hir::TypeTest::Iface(id),
            },
            Ty::Bool,
            span,
        );
        let mut recv = v.clone();
        recv.ty = iface;
        let call = mk(
            ExprKind::CallIface {
                iface: id,
                method: 0,
                args: vec![recv],
            },
            Ty::Str,
            span,
        );
        let other = mk(ExprKind::Convert(Box::new(v)), Ty::Str, span);
        let value = mk(
            ExprKind::Cond {
                cond: Box::new(test),
                then: Box::new(call),
                else_: Box::new(other),
            },
            Ty::Str,
            span,
        );
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            Ty::Str,
            span,
        )
    }

    /// A function with fewer parameters than the expected function type
    /// (`xs.filter(isOdd)`, as TypeScript allows): `f` (a function or a
    /// `const`) becomes `(a0, .., am) => f(a0, .., an)`.
    pub(crate) fn fewer_params(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        x: hir::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let Some((want, want_ret)) = expected.and_then(|t| t.non_null().signature()) else {
            return x;
        };
        let Some((have, have_ret)) = x.ty.signature() else {
            return x;
        };
        let immutable = matches!(
            self.resolve_name(ctx, &id.name),
            Some(
                Binding::Func(_)
                    | Binding::Local { mutable: false, .. }
                    | Binding::Global { mutable: false, .. }
            )
        );
        let n = have.len().min(want.len());
        // Extra parameters are allowed when they take `undefined` (as
        // `resolve` of a `Promise<void>` passed to `setTimeout`).
        let extra_ok = have[n..]
            .iter()
            .all(|t| *t == Ty::Void || t.has_member(Ty::Undefined));
        if have.len() == want.len() || have[..n] != want[..n] || !extra_ok {
            return x;
        }
        let span = id.span;
        // A variable is read once, into a constant.
        let mut stmts = Vec::new();
        let callee = if immutable {
            ast::Expr {
                kind: ast::ExprKind::Ident(id.clone()),
                span,
            }
        } else {
            self.bind_temp(ctx, x, &mut stmts)
        };
        let arg = |i: usize| ast::Ident {
            name: format!("#arg{i}"),
            span,
        };
        let call = ast::Expr {
            kind: ast::ExprKind::Call {
                optional: false,
                callee: Box::new(callee),
                type_args: Vec::new(),
                args: (0..have.len())
                    .map(|i| ast::Expr {
                        kind: ast::ExprKind::Ident(if i < n {
                            arg(i)
                        } else {
                            ast::Ident {
                                name: "undefined".into(),
                                span,
                            }
                        }),
                        span,
                    })
                    .collect(),
            },
            span,
        };
        // A `void` callback ignores the function's result.
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let lam = ast::Lambda {
            name: None,
            params: (0..want.len())
                .map(|i| ast::Param {
                    name: arg(i),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                })
                .collect(),
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(want), Some(want_ret));
        if stmts.is_empty() {
            return value;
        }
        let ty = value.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// Checks `e`. The result has a literal type only where `expected`
    /// has one (`let d: "up" | "down" = "up"`) or for the initializer of a
    /// `const` (`keep_literals`); elsewhere literal types are widened to
    /// their bases (the same representation).
    pub(crate) fn check_expr(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let keep = std::mem::take(&mut self.keep_literals)
            || wants_literal(expected)
            || self.infer_literals;
        let keep_unions = std::mem::take(&mut self.keep_literal_unions);
        // (Branches keep their literals for a union of them to be kept.)
        let saved = std::mem::replace(&mut self.literal_ctx, keep || keep_unions);
        let missing_ok = std::mem::take(&mut self.missing_ok);
        let expected = expected.map(Ty::flat);
        self.index_missing_ok = missing_ok && matches!(e.kind, ast::ExprKind::Index { .. });
        self.ident_missing_ok = missing_ok && matches!(e.kind, ast::ExprKind::Ident(_));
        self.dict_missing_ok = missing_ok
            && matches!(
                e.kind,
                ast::ExprKind::Member { .. } | ast::ExprKind::Index { .. }
            );
        // (Type arguments may name local variables: `signal<keyof typeof
        // ranges>(...)`.)
        let typeof_args = match &e.kind {
            ast::ExprKind::Call { type_args, .. } | ast::ExprKind::New { type_args, .. } => {
                type_args.iter().any(crate::typeops::has_typeof)
            }
            _ => false,
        };
        let mut x = if typeof_args {
            let locals = self.typeof_locals_of(ctx);
            let saved = std::mem::replace(&mut self.typeof_locals, locals);
            let x = self.check_expr_inner(ctx, e, expected);
            self.typeof_locals = saved;
            x
        } else {
            self.check_expr_inner(ctx, e, expected)
        };
        if crate::hirwalk::expr_has_effect(&x) {
            ctx.effects += 1;
        }
        self.literal_ctx = saved;
        // As in TypeScript, fresh literals widen (`"a"`, `cond ? 1 : 2`, a
        // `const` of a literal): a variable, property or result declared
        // with a union of literals keeps it (`outcome: Outcome`), and so
        // does a type assertion (`"a" as E`, `x as const`).
        // (Single literal types widen as before; a union of several literals
        // that is not fresh, an enumeration such as `Outcome`, is kept.)
        let as_like = matches!(
            e.kind,
            ast::ExprKind::As { .. } | ast::ExprKind::ConstAssert(_)
        );
        let several = several_literals(x.ty);
        let widen = if several {
            !keep_unions && self.fresh_literal(ctx, e)
        } else {
            self.fresh_literal(ctx, e)
        };
        if !keep && !as_like && widen {
            x.ty = x.ty.widened();
        }
        // An integer of the prelude or an extension (`xs.length`, a byte of
        // a `Uint8Array`) in user code: a `number`, user code having only
        // `number` (design doc 1.3). (Not the checker's own temporaries, nor
        // where an integer is asked for.)
        if is_internal_numeric(x.ty)
            && !expected.is_some_and(is_internal_numeric)
            && !matches!(&e.kind, ast::ExprKind::Ident(id) if id.name.starts_with('#'))
            && !self.in_prelude(e.span)
        {
            let span = x.span;
            x = mk(ExprKind::Convert(Box::new(x)), Ty::F64, span);
        }
        x
    }

    /// Whether `e` is a fresh literal, whose literal type widens where no
    /// literal type is expected.
    fn fresh_literal(&self, ctx: &FnCtx, e: &ast::Expr) -> bool {
        use ast::ExprKind as E;
        match &e.kind {
            E::Number { .. }
            | E::Str(_)
            | E::Bool(_)
            | E::Template { .. }
            | E::Unary { .. }
            | E::Binary { .. } => true,
            E::Cond { then, else_, .. } => {
                self.fresh_literal(ctx, then) && self.fresh_literal(ctx, else_)
            }
            E::Logical { lhs, rhs, .. } => {
                self.fresh_literal(ctx, lhs) && self.fresh_literal(ctx, rhs)
            }
            // A `const` of a literal (`const a = "x"; let b = a`), or a
            // variable declared without literal types narrowed to one (`s
            // === "linux"`: the literal compared with, as in TypeScript).
            E::Ident(id) => match self.lookup(ctx, &id.name) {
                Some(Binding::Local { id, .. }) => {
                    let declared = ctx.locals[id.0 as usize].ty;
                    ctx.const_locals.contains_key(&id) || declared.widened() == declared
                }
                Some(Binding::Global { id, .. }) => {
                    let declared = self.globals[id.0 as usize].ty;
                    self.const_globals.contains_key(&id)
                        || declared.is_some_and(|d| d.widened() == d)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn check_expr_inner(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        self.in_loop = ctx.labels.iter().any(|l| l.is_loop);
        if ctx.probing && !ctx.evolving.is_empty() {
            self.evolve(ctx, e);
        }
        let span = e.span;
        if let Some(e) = self.strip_global_this(ctx, e) {
            return self.check_expr(ctx, &e, expected);
        }
        // (`new Array(n).fill(v)` takes its element type from the expected
        // type, as calls do.)
        let saved = std::mem::replace(&mut self.call_expected, expected.map(|t| (span, t)));
        let filled = self.array_fill(ctx, e);
        self.call_expected = saved;
        if let Some(e) = filled {
            return e;
        }
        let ast_expr = e;
        if let Some((value, is_int)) = numeric_literal(e) {
            return self.literal(value, is_int, expected, span);
        }
        if matches!(
            e.kind,
            ast::ExprKind::Member { .. } | ast::ExprKind::Call { .. }
        ) {
            if let Some(r) = self.ns_rewrite(ctx, e) {
                return self.check_expr(ctx, &r, expected);
            }
        }
        match &e.kind {
            ast::ExprKind::Chain(inner) => self.optional_chain(ctx, inner, expected, false),
            ast::ExprKind::Number { .. } => unreachable!("handled above"),
            ast::ExprKind::Bool(b) => mk(
                ExprKind::Const(Const::Bool(*b)),
                Ty::lit(Lit::Bool(*b)),
                span,
            ),
            ast::ExprKind::Str(s) => mk(
                ExprKind::Const(Const::Str(s.clone())),
                Ty::lit(Lit::Str(s.clone())),
                span,
            ),
            ast::ExprKind::Template { quasis, exprs } => {
                self.check_template(ctx, quasis, exprs, expected, span)
            }
            ast::ExprKind::Ident(id) => self.check_ident_expr(ctx, id, expected, span),
            ast::ExprKind::Comma(items) => self.check_comma(ctx, items, expected, span),
            ast::ExprKind::Spread(_) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "spread is only implemented for the rest parameter of a call",
                    span,
                );
                error_expr(span)
            }
            ast::ExprKind::Instantiation { expr, type_args } => {
                self.check_instantiation(ctx, expr, type_args, expected, span)
            }
            ast::ExprKind::ClassExpr { qualified, .. } => {
                self.check_class_expr(ctx, qualified, span)
            }
            ast::ExprKind::Unary { op, expr } => self.unary(ctx, *op, expr, expected, span),
            ast::ExprKind::As { expr, ty } => self.check_as(ctx, expr, ty, span),
            ast::ExprKind::Satisfies { expr, ty } => {
                let target = self.resolve_type_in(ctx, ty);
                // An object literal satisfying a dictionary (`{ a: {..} }
                // satisfies Record<string, G>`): an object of its own
                // properties, each of the dictionary's value type (as in
                // TypeScript, where `satisfies` only gives the context).
                let context = match (&expr.kind, target.dict_value()) {
                    (ast::ExprKind::Object(props), Some(v))
                        if target.non_null() == target
                            && !props.iter().any(|(k, _)| k.name == "...") =>
                    {
                        Some(Ty::object(
                            props.iter().map(|(k, _)| (k.name.clone(), v)).collect(),
                        ))
                    }
                    _ => None,
                };
                // (Each property checked against the value type: what
                // satisfying the dictionary requires.)
                if let Some(c) = context {
                    return self.check_expr_coerce(ctx, expr, c);
                }
                let x = self.check_expr(ctx, expr, Some(target));
                // Only checked: the expression keeps its own type.
                let _ = self.coerce(x.clone(), target);
                x
            }
            ast::ExprKind::ConstAssert(inner) => {
                self.check_const_assert(ctx, inner, expected, span)
            }
            // A JSX element: the component's result (or a fragment's
            // children) as the JSX element type.
            // (Compiled when parsed, see `tsl_syntax::jsx`.)
            ast::ExprKind::JsxElement(_) => error_expr(span),
            ast::ExprKind::Jsx(inner, elem) => {
                let elem = self.resolve_type(elem);
                if elem == Ty::Error {
                    return self.check_expr(ctx, inner, None);
                }
                // (A fragment's array: as the element type's array member.)
                let expected = match inner.kind {
                    ast::ExprKind::Array(_) => {
                        elem.members().into_iter().find(|m| m.elem().is_some())
                    }
                    _ => Some(elem),
                };
                // A component taking no props (`function App()`) used without
                // attributes or children (`<App />`): called without them.
                let without_props;
                let inner: &ast::Expr = match &inner.kind {
                    ast::ExprKind::Call {
                        callee,
                        args,
                        type_args,
                        optional,
                    } if matches!(args.as_slice(), [a] if matches!(&a.kind, ast::ExprKind::Object(ps) if ps.is_empty()))
                        && self
                            .speculate(|c| c.check_expr(ctx, callee, None).ty)
                            .0
                            .signature()
                            .is_some_and(|(ps, _)| ps.is_empty()) =>
                    {
                        without_props = ast::Expr {
                            kind: ast::ExprKind::Call {
                                callee: callee.clone(),
                                args: Vec::new(),
                                type_args: type_args.clone(),
                                optional: *optional,
                            },
                            span: inner.span,
                        };
                        &without_props
                    }
                    _ => inner,
                };
                let with_ref;
                let inner: &ast::Expr = match self.jsx_ref_assign(ctx, inner) {
                    Some(e) => {
                        with_ref = e;
                        &with_ref
                    }
                    None => inner,
                };
                let x = self.check_expr(ctx, inner, expected);
                self.coerce(x, elem)
            }
            ast::ExprKind::Binary { op, lhs, rhs } => {
                self.binary(ctx, *op, lhs, rhs, expected, span)
            }
            ast::ExprKind::Logical {
                op: ast::LogicalOp::Coalesce,
                lhs,
                rhs,
            } => self.coalesce(ctx, lhs, rhs, expected, span),
            ast::ExprKind::Logical { op, lhs: l, rhs: r } => {
                self.logical_value(ctx, *op == ast::LogicalOp::And, l, r, expected, span)
            }
            ast::ExprKind::Cond {
                cond: c,
                then,
                else_,
            } => self.check_cond_expr(ctx, c, then, else_, expected, span),
            ast::ExprKind::Assign { op, target, value } => {
                self.assign(ctx, *op, target, value, span)
            }
            ast::ExprKind::Update { op, prefix, target } => {
                self.update(ctx, target, *op == ast::UpdateOp::Inc, *prefix, span)
            }
            // `?.` links are resolved by `optional_chain` (they occur only in
            // a `Chain`).
            ast::ExprKind::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                // An arrow function called at once (`(() => { ... })()`)
                // returns the expected type, as TypeScript types its result
                // in context.
                if let (ast::ExprKind::Lambda(lam), Some(t), true) =
                    (&callee.kind, expected, args.is_empty())
                {
                    if lam.params.is_empty()
                        && lam.ret.is_none()
                        && !lam.is_async
                        && !lam.is_generator
                        && type_args.is_empty()
                        && t.is_value()
                        && !t.is_dynamic()
                    {
                        let mut lam = (**lam).clone();
                        lam.ret = Some(ast::TypeExpr::Internal(t.to_raw(), callee.span));
                        let call = ast::Expr {
                            kind: ast::ExprKind::Call {
                                optional: false,
                                callee: Box::new(ast::Expr {
                                    kind: ast::ExprKind::Lambda(Box::new(lam)),
                                    span: callee.span,
                                }),
                                type_args: Vec::new(),
                                args: Vec::new(),
                            },
                            span,
                        };
                        return self.check_expr(ctx, &call, None);
                    }
                }
                let saved = std::mem::replace(&mut self.call_expected, expected.map(|t| (span, t)));
                let e = self.call_spread(ctx, callee, type_args, args, span);
                self.call_expected = saved;
                e
            }
            ast::ExprKind::Array(items)
                if items
                    .iter()
                    .any(|x| matches!(x.kind, ast::ExprKind::Spread(_))) =>
            {
                match self.tuple_spread_literal(ctx, items, expected, span) {
                    Some(x) => x,
                    None => self.spread_array(ctx, items, expected, span),
                }
            }
            ast::ExprKind::Array(items) if !tuple_targets(expected, items.len()).is_empty() => {
                // (Of several tuples of its length, the first it is one of:
                // `["stock", "In stock"] | ["sale", "On sale"]`.)
                let ts = tuple_targets(expected, items.len());
                let t = if ts.len() == 1 {
                    ts[0]
                } else {
                    ts.iter()
                        .copied()
                        .find(|&t| {
                            let (_, d) = self
                                .speculate(|c| c.check_tuple_literal(ctx, items, Some(t), span));
                            !d.has_errors()
                        })
                        .unwrap_or(ts[0])
                };
                self.check_tuple_literal(ctx, items, Some(t), span)
            }
            ast::ExprKind::Array(items) => self.array_literal(ctx, items, expected, span),
            ast::ExprKind::Object(props) if props.iter().any(|(k, _)| k.name == "...") => {
                match self.union_spread(ctx, props, expected, span) {
                    Some(e) => e,
                    None => self.check_object_spread(ctx, props, expected, span),
                }
            }
            ast::ExprKind::ObjectComputed(entries) => {
                self.check_object_computed(ctx, entries, expected, span)
            }
            ast::ExprKind::Mapped {
                param,
                source,
                as_name,
                value,
            } => self.check_mapped(ctx, param, source, as_name.as_ref(), value, expected, span),
            ast::ExprKind::Object(props) => self.object_literal(ctx, props, expected, span),
            ast::ExprKind::AssignPattern { pattern, value } => {
                self.check_assign_pattern(ctx, pattern, value, span)
            }
            ast::ExprKind::Await(x) => self.check_await(ctx, x, span),
            ast::ExprKind::BigInt(digits) => self.bigint_literal(digits, span),
            ast::ExprKind::Yield { arg, delegate } => {
                self.check_yield(ctx, arg.as_deref(), *delegate, span)
            }
            ast::ExprKind::Lambda(lam) => self.check_lambda(ctx, lam, expected),
            ast::ExprKind::This if ctx.is_lambda => match self.capture(ctx, "this") {
                Some(i) => self.read_capture(ctx, i, span),
                None => {
                    self.error(
                        codes::NO_THIS,
                        "`this` can only be used inside methods, constructors and arrow functions \
                         within them",
                        span,
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::This => match ctx.this_class {
                Some(c) => mk(
                    ExprKind::Load(Place::Local(hir::LocalId(0))),
                    self.classes[c].ty,
                    span,
                ),
                None => {
                    self.error(
                        codes::NO_THIS,
                        "`this` can only be used inside methods and constructors",
                        span,
                    );
                    error_expr(span)
                }
            },
            ast::ExprKind::Super => {
                self.error(
                    codes::SUPER,
                    "`super` can only be used as `super(...)` or `super.method(...)`",
                    span,
                );
                error_expr(span)
            }
            ast::ExprKind::New {
                class,
                type_args,
                args,
            } => self.check_new(ctx, class, type_args, args, expected, span),
            ast::ExprKind::NewExpr {
                callee,
                type_args,
                args,
            } => self.new_from_value(ctx, callee, type_args, args, span),
            ast::ExprKind::InstanceOf { expr, class } => {
                self.check_instanceof(ctx, expr, class, span)
            }
            ast::ExprKind::InstanceOfExpr { expr, rhs } => {
                let x = self.check_expr(ctx, expr, None);
                self.instanceof_value(ctx, x, rhs, span)
            }
            ast::ExprKind::Member {
                object, property, ..
            } => self.check_member_expr(ctx, ast_expr, object, property, span),
            ast::ExprKind::Index { object, index, .. } => {
                let missing_ok = std::mem::take(&mut self.index_missing_ok);
                self.dict_missing_ok = false;
                if let Some(e) = self.enum_index(ctx, e) {
                    return self.check_expr(ctx, &e, expected);
                }
                let obj = self.check_expr(ctx, object, None);
                self.match_missing_ok = missing_ok;
                self.dict_missing_ok = missing_ok;
                let x = self.index_expr(ctx, obj, object.span, index, span);
                self.match_missing_ok = false;
                self.dict_missing_ok = false;
                // A narrowed tuple element (`r[0]` after `r[0] !== null`).
                if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, e) {
                    if let Some(t) = self.narrowed(ctx, &key) {
                        return self.narrow_path_read(ctx, &key, x, t);
                    }
                }
                x
            }
            ast::ExprKind::Null => mk(ExprKind::Const(hir::Const::Null), Ty::Null, span),
            ast::ExprKind::NonNull(inner) => self.check_non_null(ctx, inner, span),
        }
    }

    /// Checks a template literal: the concatenation of its parts.
    fn check_template(
        &mut self,
        ctx: &mut FnCtx,
        quasis: &[String],
        exprs: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let mut parts = Vec::new();
        // In the context of a literal type, the strings it can be when its
        // values are of literal types (`` `h${level}` `` of `"h1" | "h2"`
        // for `level: 1 | 2`), as TypeScript's template literal types.
        let mut values = wants_literal(expected).then(|| vec![String::new()]);
        for (i, q) in quasis.iter().enumerate() {
            if !q.is_empty() {
                parts.push(mk(ExprKind::Const(Const::Str(q.clone())), Ty::Str, span));
            }
            if let Some(vs) = &mut values {
                vs.iter_mut().for_each(|v| v.push_str(q));
            }
            if let Some(x) = exprs.get(i) {
                let x = self.check_expr(ctx, x, None);
                values = values.and_then(|vs| {
                    let texts = literal_texts(x.ty)?;
                    (vs.len() * texts.len() <= 64).then(|| {
                        vs.iter()
                            .flat_map(|v| texts.iter().map(move |t| format!("{v}{t}")))
                            .collect()
                    })
                });
                parts.push(self.stringify(ctx, x));
            }
        }
        let ty = match values {
            Some(vs) => Ty::literal(Ty::Str, vs.into_iter().map(hir::Lit::Str).collect()),
            None => Ty::Str,
        };
        mk(ExprKind::Concat(parts), ty, span)
    }

    /// Checks an identifier used as a value.
    fn check_ident_expr(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // A generic function as a value: its type arguments come
        // from the expected function type.
        if let Some(Binding::Func(f)) = self.resolve_name(ctx, &id.name) {
            if !self.funcs[f.0 as usize].type_params.is_empty() {
                // (adapted when it has fewer parameters, as below)
                let x = self.generic_value(f, &[], expected, span);
                return self.fewer_params(ctx, id, x, expected);
            }
        }
        if let Some(Binding::Namespace(i)) = self.resolve_name(ctx, &id.name) {
            let ns = self.module.namespaces[i].clone();
            if !ns.starts_with('#') {
                return self.namespace_value(ctx, i, expected, span);
            }
            if ns.starts_with("#m") {
                return self.module_namespace_value(ctx, &ns, expected, span);
            }
        }
        let x = self.ident(ctx, id);
        let x = self.rest_adapter(ctx, id, x, expected);
        self.fewer_params(ctx, id, x, expected)
    }

    /// A function without a rest parameter where one with a rest parameter
    /// is expected (`setTimeout(resolve, 10)` for `(...args: unknown[]) =>
    /// void`): a function taking the rest and passing its first elements
    /// (`undefined` when missing), as JavaScript calls it.
    fn rest_adapter(
        &mut self,
        ctx: &mut FnCtx,
        id: &ast::Ident,
        x: hir::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        let Some(want_ty) = expected.map(|t| t.non_null()).filter(|t| t.has_rest()) else {
            return x;
        };
        let (Some((want, want_ret)), Some((have, have_ret))) =
            (want_ty.signature(), x.ty.signature())
        else {
            return x;
        };
        if x.ty.has_rest() || want.is_empty() {
            return x;
        }
        let fixed = want.len() - 1;
        let elem = want[fixed].elem().unwrap_or(Ty::Unknown);
        let maybe = Ty::union([elem, Ty::Undefined]);
        // (Rest arguments of unknown types, `(...args: any[]) => void`:
        // passed with `as`, checked at run time where the function takes a
        // narrower type, `setTimeout(resolve, ms)`.)
        let checked = |t: Ty| elem.is_dynamic() && !(t == Ty::Unknown || maybe.within(t));
        let fits = have.len() >= fixed
            && have[..fixed] == want[..fixed]
            && have[fixed..]
                .iter()
                .all(|&t| t == Ty::Unknown || maybe.within(t) || t == maybe || elem.is_dynamic());
        if !fits || !(want_ret == Ty::Void || have_ret == want_ret) {
            return x;
        }
        let span = id.span;
        let immutable = matches!(
            self.resolve_name(ctx, &id.name),
            Some(
                Binding::Func(_)
                    | Binding::Local { mutable: false, .. }
                    | Binding::Global { mutable: false, .. }
            )
        );
        let mut stmts = Vec::new();
        let callee = if immutable {
            ast::Expr {
                kind: ast::ExprKind::Ident(id.clone()),
                span,
            }
        } else {
            self.bind_temp(ctx, x, &mut stmts)
        };
        let e = |kind| ast::Expr { kind, span };
        let ident = |name: String| ast::Ident { name, span };
        let args: Vec<ast::Expr> = (0..have.len())
            .map(|i| {
                if i < fixed {
                    e(ast::ExprKind::Ident(ident(format!("#arg{i}"))))
                } else {
                    // `#rest.at(k)`
                    let at = e(ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(e(ast::ExprKind::Member {
                            object: Box::new(e(ast::ExprKind::Ident(ident("#rest".into())))),
                            property: ident("at".into()),
                            optional: false,
                        })),
                        type_args: Vec::new(),
                        args: vec![e(ast::ExprKind::Number {
                            value: (i - fixed) as f64,
                            is_int: true,
                        })],
                    });
                    if checked(have[i]) {
                        e(ast::ExprKind::As {
                            expr: Box::new(at),
                            ty: ast::TypeExpr::Internal(have[i].to_raw(), span),
                        })
                    } else {
                        at
                    }
                }
            })
            .collect();
        let call = e(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(callee),
            type_args: Vec::new(),
            args,
        });
        let body = if want_ret == Ty::Void && have_ret != Ty::Void {
            ast::LambdaBody::Block(ast::Block {
                stmts: vec![ast::Stmt {
                    kind: ast::StmtKind::Expr(call),
                    span,
                }]
                .into(),
                span,
            })
        } else {
            ast::LambdaBody::Expr(Box::new(call))
        };
        let param = |name: String, rest: bool| ast::Param {
            name: ident(name),
            ty: None,
            optional: false,
            default: None,
            rest,
            pattern: None,
            span,
        };
        let mut params: Vec<ast::Param> = (0..fixed)
            .map(|i| param(format!("#arg{i}"), false))
            .collect();
        params.push(param("#rest".into(), true));
        let lam = ast::Lambda {
            name: None,
            params,
            ret: None,
            body,
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        };
        let value = self.check_lambda_with(ctx, &lam, Some(want), Some(want_ret));
        if stmts.is_empty() {
            return value;
        }
        let ty = value.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// Checks a comma expression `a, b, c`.
    fn check_comma(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let (last, init) = items.split_last().expect("a comma expression");
        let stmts = init
            .iter()
            .map(|x| hir::Stmt::Expr(self.check_expr(ctx, x, None)))
            .collect();
        let value = self.check_expr(ctx, last, expected);
        let ty = value.ty;
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// Checks an instantiation expression `f<T>` / `C<T>`.
    fn check_instantiation(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        type_args: &[ast::TypeExpr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        if let ast::ExprKind::Ident(id) = &expr.kind {
            match self.resolve_name(ctx, &id.name) {
                Some(Binding::Func(f)) if !self.funcs[f.0 as usize].type_params.is_empty() => {
                    return self.generic_value(f, type_args, expected, span);
                }
                Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => {
                    let tys: Vec<Ty> = type_args
                        .iter()
                        .map(|t| self.resolve_type_in(ctx, t))
                        .collect();
                    return match self.instantiate_class(c, tys, span) {
                        Some(inst) => self.class_as_value(inst, span),
                        None => error_expr(span),
                    };
                }
                _ => {}
            }
        }
        self.error(
            codes::TYPE_MISMATCH,
            "type arguments can only be given to a generic function or class here",
            span,
        );
        error_expr(span)
    }

    /// Checks a class expression: the class value, after staging its captures.
    fn check_class_expr(&mut self, ctx: &mut FnCtx, qualified: &str, span: Span) -> hir::Expr {
        let Some(Binding::Class(c)) = self.module_scope.get(qualified).copied() else {
            return error_expr(span);
        };
        self.bind_class_captures(ctx, c);
        let stmts = self.stage_class_captures_stmts(ctx, c, span);
        let val = self.class_as_value(c, span);
        if stmts.is_empty() {
            val
        } else {
            let ty = val.ty;
            mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(val),
                },
                ty,
                span,
            )
        }
    }

    /// Checks `expr as T`.
    fn check_as(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        ty: &ast::TypeExpr,
        span: Span,
    ) -> hir::Expr {
        let target = self.resolve_type_in(ctx, ty);
        // An object literal without all of the target's properties (`{} as
        // T`): checked as it is, then given the type (design doc 11.17).
        let x = if matches!(expr.kind, ast::ExprKind::Object(_)) && target.is_structural() {
            let (x, diags) = self.speculate(|c| c.check_expr(ctx, expr, Some(target)));
            if diags.iter().any(|d| d.severity == Severity::Error) {
                self.check_expr(ctx, expr, None)
            } else {
                self.diags.extend(diags);
                x
            }
        } else {
            self.check_expr(ctx, expr, Some(target))
        };
        if let (Some(_), Some(elems)) = (x.ty.elem(), crate::typeops::tuple_elems(target)) {
            if elems.is_empty() && x.ty == Ty::array(Ty::Never) {
                return x;
            }
            if !elems.is_empty() {
                self.diags.push(
                            Diagnostic::error(
                                codes::TYPE_MISMATCH,
                                format!("cannot convert `{}` to `{target}` with `as`", x.ty),
                            )
                            .with_span(span)
                            .with_help(
                                "an array is not a tuple; build the tuple from its elements, e.g. `[a[0], a[1]]`",
                            ),
                        );
                return error_expr(span);
            }
        }
        self.as_cast(x, target, span)
    }

    /// Checks a conditional expression `c ? then : else_`.
    #[allow(clippy::too_many_arguments)]
    fn check_cond_expr(
        &mut self,
        ctx: &mut FnCtx,
        c: &ast::Expr,
        then: &ast::Expr,
        else_: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (`const d = c ? "up" : "down"` has type `"up" | "down"`.)
        let keep = self.literal_ctx;
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        let saved = ctx.narrow.clone();
        // An empty array in one branch (`wide ? xs.map(f) : []`): an array
        // of the other branch's type, as TypeScript's `never[]` joins it.
        let empty =
            |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Array(items) if items.is_empty());
        let then_expected = if expected.is_none() && empty(then) && !empty(else_) {
            self.apply_facts(ctx, &f);
            let (other, _) = self.speculate(|c| c.check_expr(ctx, else_, None));
            ctx.narrow = saved.clone();
            // (Of a tuple, `["quote"] as const`, the array of its elements.)
            Some(other.ty.tuple_array().unwrap_or(other.ty)).filter(|t| t.elem().is_some())
        } else {
            expected
        };
        self.apply_facts(ctx, &t);
        self.keep_literals = keep;
        let (then_ast, else_ast) = (then, else_);
        let then = self.check_expr(ctx, then, then_expected);
        ctx.narrow = saved.clone();
        self.apply_facts(ctx, &f);
        let hint = if then.ty.is_numeric() && !(keep && wants_literal(expected)) {
            Some(then.ty.repr())
        } else if expected.is_none()
            && empty(else_)
            && then.ty.tuple_array().unwrap_or(then.ty).elem().is_some()
        {
            Some(then.ty.tuple_array().unwrap_or(then.ty))
        } else {
            expected
        };
        self.keep_literals = keep;
        let else_ = self.check_expr(ctx, else_, hint);
        // (The tuple of the other branch as the array the empty one is.)
        let (then, else_) = match (then.ty.tuple_array(), else_.ty.tuple_array()) {
            (Some(a), None) if empty(else_ast) && else_.ty == a => (self.coerce(then, a), else_),
            (None, Some(b)) if empty(then_ast) && then.ty == b => (then, self.coerce(else_, b)),
            _ => (then, else_),
        };
        let (at, bt) = (then.ty, else_.ty);
        // Object literals with different properties (`c ? { x: 1 } : {}`):
        // one object type with the properties of both, those missing in one
        // `T | undefined`, as TypeScript's normalization of object literal
        // unions reads them; both built with that layout.
        if let (None, Some(n)) = (
            expected,
            self.normalized_literals(then_ast, else_ast, at, bt),
        ) {
            ctx.narrow = saved.clone();
            self.apply_facts(ctx, &t);
            let a = self.check_expr_coerce(ctx, then_ast, n);
            ctx.narrow = saved.clone();
            self.apply_facts(ctx, &f);
            let b = self.check_expr_coerce(ctx, else_ast, n);
            ctx.narrow = saved;
            return mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(a),
                    else_: Box::new(b),
                },
                n,
                span,
            );
        }
        ctx.narrow = saved;
        // Branches each of the expected type whose union is not (`c ? 0 :
        // tip` for `number | { topLeft?: number; ... }`, `tip` an object
        // read by name as the member): each converted to it, as TypeScript
        // checks each branch against the contextual type.
        if let Some(exp) = expected.filter(|e| {
            at != bt && at.is_value() && bt.is_value() && *e != Ty::Void && !e.is_dynamic()
        }) {
            if self.can_coerce_to(at, exp)
                && self.can_coerce_to(bt, exp)
                && !self.can_coerce_to(Ty::union([at, bt]), exp)
            {
                let (a, b) = (self.coerce(then, exp), self.coerce(else_, exp));
                return mk(
                    ExprKind::Cond {
                        cond: Box::new(cond),
                        then: Box::new(a),
                        else_: Box::new(b),
                    },
                    exp,
                    span,
                );
            }
        }
        // Functions one of which converts to the other (`head ? TableHead :
        // TableCell`, their props alike): of that type, as TypeScript's
        // subtype reduction of a conditional's union reads them.
        let fn_join = |c: &mut Self| -> Option<Ty> {
            if at == bt || at.signature().is_none() || bt.signature().is_none() {
                return None;
            }
            if c.can_coerce_to(bt, at) {
                Some(at)
            } else if c.can_coerce_to(at, bt) {
                Some(bt)
            } else {
                None
            }
        };
        let join = fn_join(self);
        let unified = match self.unify(then.clone(), else_.clone()) {
            Ok(v) => Ok(v),
            Err(e) if join.is_some() => match join {
                Some(j) => Ok((
                    self.coerce(then.clone(), j),
                    self.coerce(else_.clone(), j),
                    j,
                )),
                None => Err(e),
            },
            Err(e) if at.is_value() && bt.is_value() => {
                // Different types: the result is their union.
                let u = Ty::union([at, bt]);
                if u == Ty::Unknown || u == Ty::Any {
                    let (a, b) = (self.coerce(then, u), self.coerce(else_, u));
                    return mk(
                        ExprKind::Cond {
                            cond: Box::new(cond),
                            then: Box::new(a),
                            else_: Box::new(b),
                        },
                        u,
                        span,
                    );
                }
                match (
                    self.coerce_to_union(then.clone(), u),
                    self.coerce_to_union(else_.clone(), u),
                ) {
                    (Ok(a), Ok(b)) => Ok((a, b, u)),
                    _ => Err(e),
                }
            }
            Err(e) => Err(e),
        };
        match unified {
            Ok((then, else_, ty)) => mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(then),
                    else_: Box::new(else_),
                },
                ty,
                span,
            ),
            // A `void` branch and a value where no value is used (`() => (c
            // ? save() : nav.pop())` for a `() => void`): `void`, the value
            // discarded.
            Err((a, b))
                if (a == Ty::Void || b == Ty::Void)
                    && matches!(expected, None | Some(Ty::Void))
                    && a != Ty::Error
                    && b != Ty::Error =>
            {
                let discard = |x: hir::Expr| {
                    if x.ty == Ty::Void {
                        return x;
                    }
                    let span = x.span;
                    mk(
                        ExprKind::Seq {
                            stmts: vec![hir::Stmt::Expr(x)],
                            value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Void, span)),
                        },
                        Ty::Void,
                        span,
                    )
                };
                mk(
                    ExprKind::Cond {
                        cond: Box::new(cond),
                        then: Box::new(discard(then)),
                        else_: Box::new(discard(else_)),
                    },
                    Ty::Void,
                    span,
                )
            }
            Err((a, b)) => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("the branches have different types: `{a}` and `{b}`"),
                    span,
                );
                error_expr(span)
            }
        }
    }

    /// `o[k] = v` with `k` a union of string literals naming properties of
    /// `o` of one type (`loaded[name] = sound`): `k === "a" ? (o.a = v) :
    /// ...`, `o` and `k` evaluated once (variables or property reads).
    /// The type of a computed key `k` with its literal types kept (`c ?
    /// "paddingLeft" : "paddingRight"`), checked without effects.
    fn key_literal_type(&mut self, ctx: &mut FnCtx, k: &ast::Expr) -> Ty {
        let (t, _) = self.speculate(|c| {
            let saved = std::mem::replace(&mut c.infer_literals, true);
            let t = c.check_expr(ctx, k, None).ty;
            c.infer_literals = saved;
            t
        });
        t
    }

    fn literal_key_assign(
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
        Some(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
    }

    /// The normalized type of conditional branches `a` / `b` (see
    /// `check_cond_expr`): both object literals of simple values (checked
    /// again with it), of object types `at` / `bt` with different
    /// properties, those in both of one type.
    fn normalized_literals(&mut self, a: &ast::Expr, b: &ast::Expr, at: Ty, bt: Ty) -> Option<Ty> {
        // (Also conditional expressions of such literals, nested.)
        fn simple(e: &ast::Expr) -> bool {
            match &e.kind {
                ast::ExprKind::Object(props) => props
                    .iter()
                    .all(|(k, v)| k.name != "..." && crate::defaults::simple_operand(v)),
                ast::ExprKind::Cond { cond, then, else_ } => {
                    crate::defaults::simple_operand(cond) && simple(then) && simple(else_)
                }
                _ => false,
            }
        }
        if !simple(a) || !simple(b) {
            return None;
        }
        let n = crate::typeops::normalized_objects(at, bt)?;
        // (Not for the same properties of other types.)
        let names = |t: Ty| {
            let mut v: Vec<String> = match t.kind() {
                tsl_hir::TyKind::Object(f) => f.into_iter().map(|x| x.0).collect(),
                _ => Vec::new(),
            };
            v.sort();
            v
        };
        (names(at) != names(bt)).then_some(n)
    }

    /// Checks an array literal whose expected type is a tuple (as an object
    /// literal with index keys).
    pub(crate) fn check_tuple_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let props: Vec<(ast::Ident, ast::Expr)> = items
            .iter()
            .enumerate()
            .map(|(i, x)| {
                (
                    ast::Ident {
                        name: i.to_string(),
                        span: x.span,
                    },
                    x.clone(),
                )
            })
            .collect();
        self.object_literal(ctx, &props, expected, span)
    }

    /// Checks an object literal with spread entries (`{ ...a, b: 1 }`).
    /// An object literal spreading a value of a union of object types
    /// (`{ ...tool, state: "done" }` for `tool: Search | Weather`): as in
    /// TypeScript, the union of the literal for each of them (`{ ...Search,
    /// state: "done" } | { ...Weather, state: "done" }`), the one for the
    /// value's type at run time. (Spreads of paths only: the value is read
    /// again to test its type.)
    fn union_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let (v, key, ty) = props
            .iter()
            .filter(|(k, _)| k.name == "...")
            .find_map(|(_, v)| {
                let (key, ty) = self.path_of(ctx, v)?;
                let ms = ty.members();
                (ms.len() > 1
                    && ms.iter().all(|&m| {
                        m.is_structural()
                            && m.elem().is_none()
                            && m.dict_value().is_none()
                            && m.signature().is_none()
                            && self.fields_of(m).is_some()
                    }))
                .then_some((v, key, ty))
            })?;
        let mut members: Vec<(Ty, usize)> = ty
            .members()
            .into_iter()
            .map(|m| (m, self.fields_of(m).map_or(0, |f| f.len())))
            .collect();
        members.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let mark = self.diags.len();
        let saved = ctx.narrow.get(&key).copied();
        let n = members.len();
        let mut branches = Vec::new();
        for (i, &(m, _)) in members.iter().enumerate() {
            let test = (i + 1 < n).then(|| {
                let id = self.iface_id(m);
                let x = self.check_expr(ctx, v, None);
                mk(
                    ExprKind::TypeTest {
                        expr: Box::new(x),
                        test: hir::TypeTest::Iface(id),
                    },
                    Ty::Bool,
                    v.span,
                )
            });
            ctx.narrow.insert(key.clone(), m);
            let obj = ast::Expr {
                kind: ast::ExprKind::Object(props.to_vec()),
                span,
            };
            let e = self.check_expr(ctx, &obj, expected);
            match saved {
                Some(t) => ctx.narrow.insert(key.clone(), t),
                None => ctx.narrow.remove(&key),
            };
            branches.push((test, e));
        }
        if self
            .diags
            .iter()
            .skip(mark)
            .any(|d| d.severity == Severity::Error)
        {
            self.diags.truncate(mark);
            return None;
        }
        let u = match expected {
            Some(t) if branches.iter().all(|(_, e)| e.ty == t) => t,
            _ => Ty::union(branches.iter().map(|(_, e)| e.ty)),
        };
        let (_, last) = branches.pop()?;
        let mut acc = self.coerce(last, u);
        while let Some((test, e)) = branches.pop() {
            let then = self.coerce(e, u);
            acc = mk(
                ExprKind::Cond {
                    cond: Box::new(test.expect("a test for each but the last")),
                    then: Box::new(then),
                    else_: Box::new(acc),
                },
                u,
                span,
            );
        }
        Some(acc)
    }

    fn check_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // If expected type is a dictionary or any spread operand is a
        // dictionary (`Record<string, V>`), build a dictionary literal.
        let is_dict_target = expected.is_some_and(|t| t.non_null().dict_value().is_some());
        let has_dict_spread = is_dict_target
            || props.iter().any(|(k, v)| {
                k.name == "..."
                    && self
                        .path_of(ctx, v)
                        .is_some_and(|(_, t)| t.non_null().dict_value().is_some())
            });
        if has_dict_spread {
            let entries: Vec<ast::ObjEntry> = props
                .iter()
                .map(|(k, v)| {
                    if k.name == "..." {
                        ast::ObjEntry::Spread(v.clone())
                    } else {
                        ast::ObjEntry::Named(k.clone(), v.clone())
                    }
                })
                .collect();
            return self.build_dict_literal(ctx, &entries, expected, span);
        }
        let mut stmts = Vec::new();
        let mut dynamic = Vec::new();
        let Some(plain) = self.expand_object_spread(ctx, props, expected, &mut stmts, &mut dynamic)
        else {
            return error_expr(span);
        };
        let value = self.object_literal(ctx, &plain, expected, span);
        let ty = value.ty;
        // The spreads of values of unknown properties: copied into the
        // object once created (declared fields converted when written).
        let value = if dynamic.is_empty() || ty == Ty::Error {
            value
        } else {
            let obj = self.bind_temp(ctx, value, &mut stmts);
            let target = self.check_expr(ctx, &obj, None);
            for d in dynamic {
                let src = self.check_expr(ctx, &d.src, None);
                let skip = mk(
                    ExprKind::ArrayLit(
                        d.skip
                            .iter()
                            .map(|k| mk(ExprKind::Const(hir::Const::Str(k.clone())), Ty::Str, span))
                            .collect(),
                    ),
                    Ty::array(Ty::Str),
                    span,
                );
                let target = self.coerce(target.clone(), Ty::Any);
                let src = self.coerce(src, Ty::Unknown);
                let call = self.call_prelude_fn_hir(
                    crate::prelude::PreludeFn::SpreadInto,
                    &[],
                    vec![target, src, skip],
                    span,
                );
                stmts.push(hir::Stmt::Expr(call));
            }
            self.check_expr(ctx, &obj, None)
        };
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// Checks `new C<T>(args)`.
    #[allow(clippy::too_many_arguments)]
    fn check_new(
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

    /// Checks `expr instanceof C` with `C` a (possibly dotted) name.
    fn check_instanceof(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        class: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let x = self.check_expr(ctx, expr, None);
        let direct_class = if !class.name.contains('.') {
            match self.lookup(ctx, &class.name) {
                Some(Binding::Class(c)) => Some(c),
                Some(Binding::Local { .. } | Binding::Captured(_) | Binding::Global { .. }) => {
                    let rhs = Self::dotted_to_expr(class);
                    return self.instanceof_value(ctx, x, &rhs, span);
                }
                _ => None,
            }
        } else if let Some(Binding::Class(c)) = self.module_get(&class.name) {
            Some(c)
        } else {
            let rhs = Self::dotted_to_expr(class);
            return self.instanceof_value(ctx, x, &rhs, span);
        };
        let Some(target) = direct_class.or_else(|| self.class_by_name(class)) else {
            return error_expr(span);
        };
        if x.ty == Ty::Error {
            return error_expr(span);
        }
        // `never` (unreachable code, e.g. an instantiation over an
        // empty tuple) is assignable to anything, as in TypeScript.
        if x.ty == Ty::Never {
            return mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span);
        }
        // In a generic instance (`v: V` with `V = string`), as tsc
        // allows on a type parameter: never an instance.
        if (!x.ty.is_reference() || x.ty == Ty::Str) && !self.type_env.is_empty() {
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(x)],
                    value: Box::new(mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span)),
                },
                Ty::Bool,
                span,
            );
        }
        if !x.ty.is_reference() || x.ty == Ty::Str {
            self.error(
                codes::TYPE_MISMATCH,
                format!("`instanceof` needs an object, found `{}`", x.ty),
                expr.span,
            );
            return error_expr(span);
        }
        // A generic class: a test for each of its instantiations
        // among the members of the operand's type (`v instanceof
        // Promise` on `Promise<number> | string`).
        if !self.classes[target].type_params.is_empty() && !x.ty.is_dynamic() {
            let classes: Vec<usize> =
                x.ty.members()
                    .into_iter()
                    .filter_map(|m| self.class_index(m))
                    .filter(|&k| k != target && self.is_instance_of(k, target))
                    .collect();
            let mut stmts = Vec::new();
            let v = self.temp(ctx, x, &mut stmts);
            let mut test: Option<hir::Expr> = None;
            for k in classes {
                let t = mk(
                    ExprKind::InstanceOf {
                        expr: Box::new(v.clone()),
                        class: hir::ClassId(k as u32),
                    },
                    Ty::Bool,
                    span,
                );
                test = Some(match test {
                    None => t,
                    Some(prev) => logical_bool(false, prev, t, span),
                });
            }
            let value =
                test.unwrap_or_else(|| mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span));
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                Ty::Bool,
                span,
            );
        }
        mk(
            ExprKind::InstanceOf {
                expr: Box::new(x),
                class: hir::ClassId(target as u32),
            },
            Ty::Bool,
            span,
        )
    }

    /// Checks `object.property`.
    fn check_member_expr(
        &mut self,
        ctx: &mut FnCtx,
        ast_expr: &ast::Expr,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        if let Some(n) = Self::rest_length(ctx, object, &property.name) {
            return mk(ExprKind::Const(Const::I32(n as i32)), Ty::I32, span);
        }
        let missing_ok = std::mem::take(&mut self.dict_missing_ok);
        if let Some(e) = self.static_member(ctx, object, property, span) {
            return e;
        }
        let obj = self.check_expr(ctx, object, None);
        self.dict_missing_ok = missing_ok;
        let e = self.member_access(ctx, obj, property, span);
        self.dict_missing_ok = false;
        // A narrowed field path (`x.f` after `x.f !== null`).
        if let Some((key @ NKey::Field(..), _)) = self.path_of(ctx, ast_expr) {
            if let Some(t) = self.narrowed(ctx, &key) {
                return self.narrow_path_read(ctx, &key, e, t);
            }
        }
        e
    }

    /// A dynamic operation on `any` values (design doc 11.17): `op` with
    /// the arguments converted to `any`; the result is `any`.
    pub(crate) fn any_prim(
        &mut self,
        op: hir::InstPrim,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let args = args.into_iter().map(|a| self.coerce(a, Ty::Any)).collect();
        mk(ExprKind::InstPrim { op, args }, Ty::Any, span)
    }

    /// A string constant (a property name) as an expression.
    pub(crate) fn str_const(name: &str, span: Span) -> hir::Expr {
        mk(ExprKind::Const(Const::Str(name.to_string())), Ty::Str, span)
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

    /// `obj.name` of an `any` value: read at run time (P2001).
    pub(crate) fn any_member(&mut self, obj: hir::Expr, name: &str, span: Span) -> hir::Expr {
        self.perf(
            codes::PERF_ANY_ACCESS,
            format!("property `{name}` of an `any` value read at run time"),
            span,
            "give the value a type",
        );
        let key = Self::str_const(name, span);
        self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span)
    }

    /// Checks `inner!`.
    fn check_non_null(&mut self, ctx: &mut FnCtx, inner: &ast::Expr, span: Span) -> hir::Expr {
        let x = match self.pop_non_null(ctx, inner) {
            Some(Ok(last)) => return last,
            Some(Err(x)) => x,
            None => self.check_expr(ctx, inner, None),
        };
        if !x.ty.is_nullable() {
            return x;
        }
        let (t, ty) = (x.ty.non_null(), x.ty);
        let checked = mk(ExprKind::NonNull(Box::new(x)), ty, span);
        self.narrow_expr(checked, t)
    }

    /// `obj.property` for a checked, non-null object.
    pub(crate) fn member_access(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let obj = str_literal_as_string(obj);
        // Any property of `never` (unreachable code) is `never`, as in
        // TypeScript.
        if obj.ty == Ty::Never {
            let span = obj.span;
            return mk(
                ExprKind::Deref {
                    expr: Box::new(obj),
                    access: hir::Access::Read(property.name.clone()),
                },
                Ty::Never,
                span,
            );
        }
        if obj.ty == Ty::Any {
            return self.any_member(obj, &property.name, span);
        }
        if obj.ty.is_dynamic() {
            self.diags.push(
                Diagnostic::error(
                    codes::NO_PROPERTY,
                    format!("`{}` cannot be read from `{}`", property.name, obj.ty),
                )
                .with_span(property.span)
                .with_help("narrow the value first, e.g. with `typeof` or `instanceof`"),
            );
            return error_expr(span);
        }
        if let Some(v) = obj.ty.dict_value() {
            let key = mk(
                ExprKind::Const(hir::Const::Str(property.name.clone())),
                Ty::Str,
                property.span,
            );
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            return self.dict_read(obj, key, v, missing_ok, span);
        }
        {
            {
                if obj.ty.is_nullable() && !obj.ty.is_nullish() {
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
                    return error_expr(span);
                }
                if let Some(class) = self.class_index(obj.ty) {
                    return self.field_read(ctx, obj, class, property, span);
                }
                if property.name == "length" {
                    if let Some(elems) = crate::typeops::tuple_elems(obj.ty) {
                        let n = mk(
                            ExprKind::Const(hir::Const::I32(elems.len() as i32)),
                            Ty::I32,
                            span,
                        );
                        return mk(
                            ExprKind::Seq {
                                stmts: vec![hir::Stmt::Expr(obj)],
                                value: Box::new(n),
                            },
                            Ty::I32,
                            span,
                        );
                    }
                }
                if obj.ty.is_structural() {
                    // A method as a value (`login.set`): bound to the object.
                    if let Some(m) = self.members_of(obj.ty) {
                        if let Some((_, params, ret)) =
                            m.methods.iter().find(|x| x.0 == property.name).cloned()
                        {
                            if !m.overloads.contains_key(&property.name) {
                                let rest = m.rest_methods.contains(&property.name);
                                return self.bound_iface_method(
                                    ctx, obj, property, params, ret, rest, span,
                                );
                            }
                        }
                    }
                    if let Some(e) = self.iface_field_read(obj, property, span) {
                        return e;
                    }
                    return error_expr(span);
                }
                // A field common to all members of a union of objects.
                if let Some(common) = self.union_common(obj.ty) {
                    let shared = self.fields_of(common).unwrap_or_default();
                    if shared.iter().any(|f| f.0 == property.name) {
                        let obj = self.narrow_expr(obj, common);
                        if let Some(e) = self.iface_field_read(obj, property, span) {
                            return e;
                        }
                        return error_expr(span);
                    }
                    if let Some(plan) = self.find_union_disc_field(obj.ty, &shared, &property.name)
                    {
                        return self.union_disc_field_read(ctx, obj, common, plan, property, span);
                    }
                }
                let obj = match self.match_info_read(ctx, obj, property, span) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                };
                // A property of every class in a union (with different
                // types): read from the object's class.
                let obj = match self.union_class_dispatch(ctx, obj, span, |this, ctx, member| {
                    this.member_access(ctx, member, property, span)
                }) {
                    Ok(e) => return e,
                    Err(obj) => obj,
                };
                // A property of every member of a union of interfaces and
                // object types, of different types (`Finish | {
                // backgroundColor: string }`): read by name, as an object
                // with that property of their union (P2005).
                let obj = match self.union_prop_view(obj.ty, &property.name) {
                    Some(view) => match self.implicit_open(obj, view) {
                        Ok(o) => return self.member_access(ctx, o, property, span),
                        Err(obj) => obj,
                    },
                    None => obj,
                };
                match (obj.ty, property.name.as_str()) {
                    (Ty::Error, _) => error_expr(span),
                    (Ty::Str, "length") => mk(ExprKind::StrLen(Box::new(obj)), Ty::I32, span),
                    (t, "length") if t.elem().is_some() => {
                        mk(ExprKind::ArrayLen(Box::new(obj)), Ty::I32, span)
                    }
                    (t, name) => {
                        self.error(
                            codes::NO_PROPERTY,
                            format!("type `{t}` has no property `{name}`"),
                            property.span,
                        );
                        error_expr(span)
                    }
                }
            }
        }
    }

    /// `obj[index]` for a checked, non-null object.
    /// `object[index]` on the checked `obj`.
    fn index_expr(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        object_span: Span,
        index: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let obj = match self.index_op_read(ctx, obj, index, span) {
            Ok(e) => return e,
            Err(obj) => obj,
        };
        if let Some(v) = obj.ty.dict_value() {
            // `d[k]` with `k` the key of `for (const k in d)`: present
            // (unless deleted meanwhile, then a `TypeError` as for `!`).
            let iter_key = match (&obj.kind, &index.kind) {
                (ExprKind::Load(place), ast::ExprKind::Ident(k)) => {
                    ctx.dict_keys.iter().any(|(dp, kn)| {
                        *kn == k.name
                            && match (dp, place) {
                                (hir::Place::Local(a), hir::Place::Local(b)) => a == b,
                                (hir::Place::Global(a), hir::Place::Global(b)) => a == b,
                                _ => false,
                            }
                    })
                }
                _ => false,
            };
            let missing_ok = std::mem::take(&mut self.dict_missing_ok);
            let key = self.check_dict_key(ctx, index);
            return self.dict_read(obj, key, v, missing_ok && !iter_key, span);
        }
        if obj.ty == Ty::Any {
            // `x[k]` of an `any` value: read at run time (P2001).
            let key = self.check_expr(ctx, index, None);
            self.perf(
                codes::PERF_ANY_ACCESS,
                "element or property of an `any` value read at run time".into(),
                span,
                "give the value a type",
            );
            return self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
        }
        if obj.ty.is_dynamic() {
            self.diags.push(
                Diagnostic::error(
                    codes::NOT_INDEXABLE,
                    "a value of type `unknown` cannot be indexed",
                )
                .with_span(obj.span)
                .with_help("narrow the value first"),
            );
            self.check_expr(ctx, index, None);
            return error_expr(span);
        }
        self.index_access(ctx, obj, index, object_span, span)
    }

    /// Checks `e` where `undefined` is an expected result (`e ?? x`,
    /// `e === undefined`, `typeof e`, `e?.p`, a condition, a value of a
    /// type that includes `undefined`): an optional chain then gives
    /// `undefined` when it short-circuits. Element reads `a[i]` / `s[i]`
    /// are `T` here too and fail out of range (a `T` is never `undefined`;
    /// `a.at(i)` is the read that may be missing).
    pub(crate) fn check_maybe_missing(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
    ) -> hir::Expr {
        match &e.kind {
            ast::ExprKind::Chain(inner) => {
                // (As in `check_expr`.)
                let keep = std::mem::take(&mut self.keep_literals) || wants_literal(expected);
                let saved = std::mem::replace(&mut self.literal_ctx, keep);
                let mut x = self.optional_chain(ctx, inner, expected, true);
                self.literal_ctx = saved;
                // (A chain is never fresh: a declared union of literals, or of
                // literals and other types, is kept as in `check_expr`.)
                if !keep && !keeps_declared_literals(x.ty) {
                    x.ty = x.ty.widened();
                }
                x
            }
            _ => {
                self.missing_ok = true;
                self.check_expr(ctx, e, expected)
            }
        }
    }

    /// Whether `ty` is the prelude's `TemplateStringsArray` (by identity: a
    /// user class of that name is not).
    pub(crate) fn is_template_strings_array(&self, ty: Ty) -> bool {
        matches!(
            (self.class_index(ty), self.prelude_get("TemplateStringsArray")),
            (Some(c), Some(Binding::Class(p))) if c == p
        )
    }

    pub(crate) fn template_strings_as_array(&self, e: hir::Expr) -> hir::Expr {
        let Some(c) = self
            .class_index(e.ty)
            .filter(|_| self.is_template_strings_array(e.ty))
        else {
            return e;
        };
        let Some((fi, _)) = self.classes[c].field("__cooked") else {
            return e;
        };
        let span = e.span;
        mk(
            ExprKind::Load(Place::Field {
                object: Box::new(e),
                class: hir::ClassId(c as u32),
                field: fi as u32,
            }),
            Ty::array(Ty::Str),
            span,
        )
    }

    /// Resolves a computed property key expression to a compile-time property
    /// name when possible: `const` string/number, enum member, or `const`
    /// `symbol` variable (`@@symL#id` / `@@symG#id`).
    pub(crate) fn static_prop_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> Option<String> {
        if let Some(c) = self.const_of(ctx, key) {
            return match c {
                Const::Str(s) => Some(s),
                Const::F64(n) if n.fract() == 0.0 && n.abs() < 1e21 => Some((n as i64).to_string()),
                _ => None,
            };
        }
        if let ast::ExprKind::Ident(id) = &key.kind {
            let sym_ty = self
                .prelude_get("__symbol")
                .as_ref()
                .and_then(|b| match *b {
                    Binding::Class(c) => Some(self.classes[c].ty),
                    _ => None,
                });
            if let Some(sty) = sym_ty {
                match self.resolve_name(ctx, &id.name) {
                    Some(Binding::Local {
                        id: l,
                        mutable: false,
                    }) if ctx.locals[l.0 as usize].ty == sty => {
                        return Some(format!("@@symL#{}", l.0));
                    }
                    Some(Binding::Global {
                        id: g,
                        mutable: false,
                    }) if self.globals[g.0 as usize].ty == Some(sty) => {
                        return Some(format!("@@symG#{}", g.0));
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn check_object_computed(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (Of a union, `"live" | Record<string, R>`, its dictionary when it
        // has no other object type.)
        let is_dict_target = expected.is_some_and(|t| {
            let ms = t.non_null().members();
            ms.iter().any(|m| m.dict_value().is_some())
                && !ms
                    .iter()
                    .any(|m| m.dict_value().is_none() && m.is_structural())
        });
        if !is_dict_target {
            let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
            let mut all_static = true;
            for en in entries {
                match en {
                    ast::ObjEntry::Named(k, v) => plain.push((k.clone(), v.clone())),
                    ast::ObjEntry::Spread(v) => {
                        if self
                            .path_of(ctx, v)
                            .is_some_and(|(_, t)| t.non_null().dict_value().is_some())
                        {
                            all_static = false;
                            break;
                        }
                        plain.push((
                            ast::Ident {
                                name: "...".into(),
                                span: v.span,
                            },
                            v.clone(),
                        ));
                    }
                    ast::ObjEntry::Computed(k, v) => match self.static_prop_key(ctx, k) {
                        Some(name) => plain.push((ast::Ident { name, span: k.span }, v.clone())),
                        None => {
                            all_static = false;
                            break;
                        }
                    },
                }
            }
            if all_static {
                let expr = ast::Expr {
                    kind: ast::ExprKind::Object(plain),
                    span,
                };
                return self.check_expr(ctx, &expr, expected);
            }
        }
        if let Some(e) = self.literal_key_object(ctx, entries, expected, span) {
            return e;
        }
        self.build_dict_literal(ctx, entries, expected, span)
    }

    /// An object literal with computed keys of string literal union types
    /// (`{ opacity: [0, 1], [axis]: [d, 0] }`, `axis: "translateX" |
    /// "translateY"`) where the expected type has one object type declaring
    /// all of those names (optional, or given by the other properties: `{
    /// ...p, [axis]: v }`): the object of the other properties as that
    /// type, then each such property assigned by its key's value (see
    /// `literal_key_assign`), as TypeScript allows.
    fn literal_key_object(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let objs: Vec<Ty> = expected?
            .members()
            .into_iter()
            .filter(|m| m.is_structural() && m.elem().is_none() && m.dict_value().is_none())
            .collect();
        let [target] = objs[..] else {
            return None;
        };
        let fields = self.fields_of(target)?;
        let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
        let mut computed: Vec<(&ast::Expr, &ast::Expr, Ty)> = Vec::new();
        // (A key naming required properties: the others give them, `{
        // ...p, [axis]: v }`.)
        let mut required = false;
        for en in entries {
            match en {
                ast::ObjEntry::Named(k, v) => plain.push((k.clone(), v.clone())),
                ast::ObjEntry::Spread(v) => plain.push((
                    ast::Ident {
                        name: "...".into(),
                        span: v.span,
                    },
                    v.clone(),
                )),
                ast::ObjEntry::Computed(k, v) => {
                    if let Some(name) = self.static_prop_key(ctx, k) {
                        plain.push((ast::Ident { name, span: k.span }, v.clone()));
                        continue;
                    }
                    if !crate::defaults::simple_operand(k) {
                        return None;
                    }
                    let kt = self.key_literal_type(ctx, k);
                    let (base, values) = kt.literals()?;
                    if base != Ty::Str {
                        return None;
                    }
                    let mut ft = None;
                    for v in values {
                        let tsl_hir::Lit::Str(name) = v else {
                            return None;
                        };
                        let (_, t) = fields.iter().find(|f| f.0 == name)?;
                        if ft.is_some_and(|f| f != *t) {
                            return None;
                        }
                        required |= !t.has_member(Ty::Undefined);
                        ft = Some(*t);
                    }
                    computed.push((k, v, ft?));
                }
            }
        }
        if computed.is_empty() {
            return None;
        }
        let mut stmts = Vec::new();
        let object = ast::Expr {
            kind: ast::ExprKind::Object(plain),
            span,
        };
        if required {
            let (_, d) = self.speculate(|c| c.check_expr_coerce(ctx, &object, target));
            if d.has_errors() {
                return None;
            }
        }
        let obj = self.check_expr_coerce(ctx, &object, target);
        if obj.ty == Ty::Error {
            return Some(obj);
        }
        let tmp = self.bind_temp(ctx, obj, &mut stmts);
        for (k, v, ft) in computed {
            let value = self.check_expr_coerce(ctx, v, ft);
            let value = self.bind_temp(ctx, value, &mut stmts);
            let set = self.literal_key_assign(ctx, &tmp, k, &value, span)?;
            stmts.push(hir::Stmt::Expr(set));
        }
        let value = self.check_expr(ctx, &tmp, None);
        let ty = value.ty;
        Some(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
    }

    pub(crate) fn index_access(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        index: &ast::Expr,
        object_span: Span,
        span: Span,
    ) -> hir::Expr {
        let obj = str_literal_as_string(obj);
        if self.is_template_strings_array(obj.ty) {
            let arr = self.template_strings_as_array(obj);
            return self.index_access(ctx, arr, index, object_span, span);
        }
        // `o[KEY]`, `o[E.A]`, `o[SYM]` on a static object / class / interface.
        if obj.ty.is_structural() || self.class_index(obj.ty).is_some() {
            if let Some(name) = self.static_prop_key(ctx, index) {
                let prop = ast::Ident {
                    name,
                    span: index.span,
                };
                return self.member_access(ctx, obj, &prop, span);
            }
        }
        // `t[0]` on a tuple, or `o[1]` on an object / class / interface with a
        // numeric property name.
        if let ast::ExprKind::Number {
            value,
            is_int: true,
        } = &index.kind
        {
            if *value >= 0.0
                && value.fract() == 0.0
                && !obj.ty.is_dynamic()
                && obj.ty != Ty::Str
                && obj.ty.elem().is_none()
                && obj.ty.dict_value().is_none()
                && (obj.ty.is_structural() || self.class_index(obj.ty).is_some())
            {
                let name = ast::Ident {
                    name: (*value as u64).to_string(),
                    span: index.span,
                };
                return self.member_access(ctx, obj, &name, span);
            }
        }
        // `o[k]` with `k` a union of string literals naming properties of
        // `o` (`variants[props.variant]`): the property `k` names (a union
        // of their types).
        if (obj.ty.is_structural() || self.class_index(obj.ty).is_some())
            && obj.ty.elem().is_none()
            && obj.ty.dict_value().is_none()
            && crate::typeops::tuple_elems(obj.ty).is_none()
        {
            // (Checked against the union of its property names.)
            let mut names: Vec<String> = Vec::new();
            if let Some(m) = self.members_of(obj.ty) {
                names.extend(m.fields.iter().map(|f| f.0.clone()));
                names.extend(
                    m.methods
                        .iter()
                        .filter_map(|f| f.0.strip_prefix("get#").map(str::to_string)),
                );
            } else if let Some(c) = self.class_index(obj.ty) {
                names.extend(self.classes[c].fields.iter().map(|f| f.name.clone()));
            }
            names.retain(|n| !n.starts_with('#'));
            let key_ty = (names.len() > 1)
                .then(|| Ty::literal(Ty::Str, names.iter().map(|n| Lit::Str(n.clone())).collect()));
            let probe = key_ty.map(|kt| {
                self.speculate(|c| {
                    let x = c.check_expr(ctx, index, Some(kt));
                    // (The key's own literals when narrower: `f[k]` with
                    // `k: "a" | "b"` reads those two.)
                    let own = x.ty;
                    let t = c.coerce(x, kt).ty;
                    if own.lit_within(kt) {
                        own
                    } else {
                        t
                    }
                })
            });
            let keys: Option<Vec<String>> = probe
                .filter(|(_, diags)| !diags.has_errors())
                .and_then(|(t, _)| t.literals())
                .and_then(|(base, values)| {
                    (base == Ty::Str)
                        .then(|| {
                            values
                                .into_iter()
                                .map(|v| match v {
                                    Lit::Str(s) => Some(s),
                                    _ => None,
                                })
                                .collect::<Option<Vec<String>>>()
                        })
                        .flatten()
                });
            if let (Some(keys), Some(kt)) = (keys.filter(|ks| ks.len() > 1), key_ty) {
                {
                    let idx = self.check_expr_coerce(ctx, index, kt);
                    let mut stmts = Vec::new();
                    let o = self.bind_temp(ctx, obj, &mut stmts);
                    let i = self.bind_temp(ctx, idx, &mut stmts);
                    let ex = |kind| ast::Expr { kind, span };
                    let prop = |k: &str| {
                        ex(ast::ExprKind::Member {
                            object: Box::new(o.clone()),
                            property: ast::Ident {
                                name: k.to_string(),
                                span,
                            },
                            optional: false,
                        })
                    };
                    let (last, rest) = keys.split_last().expect("several keys");
                    let mut chain = prop(last);
                    for k in rest.iter().rev() {
                        chain = ex(ast::ExprKind::Cond {
                            cond: Box::new(ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Eq,
                                lhs: Box::new(i.clone()),
                                rhs: Box::new(ex(ast::ExprKind::Str(k.clone()))),
                            })),
                            then: Box::new(prop(k)),
                            else_: Box::new(chain),
                        });
                    }
                    let value = self.check_expr(ctx, &chain, None);
                    let ty = value.ty;
                    return mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(value),
                        },
                        ty,
                        span,
                    );
                }
            }
        }
        // `t[i]` on a tuple with an index known only at run time: the
        // element at `i` (a union of the element types), a `RangeError`
        // out of bounds as for arrays.
        if let Some(elems) = crate::typeops::tuple_elems(obj.ty).filter(|e| !e.is_empty()) {
            let idx = self.check_index(ctx, index);
            if idx.ty == Ty::Error {
                return error_expr(span);
            }
            let mut stmts = Vec::new();
            let t = self.bind_temp(ctx, obj, &mut stmts);
            let i = self.bind_temp(ctx, idx, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let num = |k: usize| {
                ex(ast::ExprKind::Number {
                    value: k as f64,
                    is_int: true,
                })
            };
            let elem = |k: usize| {
                ex(ast::ExprKind::Index {
                    object: Box::new(t.clone()),
                    index: Box::new(num(k)),
                    optional: false,
                })
            };
            // (Out of bounds: indexing an array of the elements throws.)
            let mut chain = ex(ast::ExprKind::Index {
                object: Box::new(ex(ast::ExprKind::Array(
                    (0..elems.len()).map(elem).collect(),
                ))),
                index: Box::new(i.clone()),
                optional: false,
            });
            for k in (0..elems.len()).rev() {
                chain = ex(ast::ExprKind::Cond {
                    cond: Box::new(ex(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Eq,
                        lhs: Box::new(i.clone()),
                        rhs: Box::new(num(k)),
                    })),
                    then: Box::new(elem(k)),
                    else_: Box::new(chain),
                });
            }
            let value = self.check_expr(ctx, &chain, None);
            let ty = value.ty;
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                ty,
                span,
            );
        }
        {
            {
                let missing_ok = std::mem::take(&mut self.match_missing_ok);
                let first =
                    matches!(index.kind, ast::ExprKind::Number { value, .. } if value == 0.0);
                let idx = self.check_index(ctx, index);
                match obj.ty {
                    Ty::Error => error_expr(span),
                    // A group of a regular expression match: a `string` (the
                    // whole match `m[0]` always is; a group that did not take
                    // part throws a `TypeError`, as an index out of bounds
                    // does), or `string | undefined` where that is expected
                    // (`m[2] ?? ""`, `if (m[2])`).
                    t if matches!(t.kind_ref(), tsl_hir::TyKind::MatchArray(_)) => {
                        let read = mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            t.elem().unwrap_or(Ty::Error),
                            span,
                        );
                        if missing_ok && !first {
                            read
                        } else {
                            mk(ExprKind::NonNull(Box::new(read)), Ty::Str, span)
                        }
                    }
                    t if t.elem().is_some() => checked_elem(mk(
                        ExprKind::Load(Place::Elem {
                            array: Box::new(obj),
                            index: Box::new(idx),
                        }),
                        t.elem().unwrap(),
                        span,
                    )),
                    Ty::Str => mk(
                        ExprKind::StrIndex {
                            string: Box::new(obj),
                            index: Box::new(idx),
                        },
                        Ty::Str,
                        span,
                    ),
                    // A union of tuples stored as arrays whose elements have
                    // one representation (`["a", "b"] | ["c", "d"]`): read as
                    // an array, the element at a known index the union of
                    // theirs.
                    t if self.tuple_union_elem(t, index).is_some() => {
                        let (ty, arr) = self.tuple_union_elem(t, index).expect("checked");
                        let mut obj = obj;
                        obj.ty = arr;
                        checked_elem(mk(
                            ExprKind::Load(Place::Elem {
                                array: Box::new(obj),
                                index: Box::new(idx),
                            }),
                            ty,
                            span,
                        ))
                    }
                    t => {
                        self.error(
                            codes::NOT_INDEXABLE,
                            format!("a value of type `{t}` cannot be indexed"),
                            object_span,
                        );
                        error_expr(span)
                    }
                }
            }
        }
    }

    pub(crate) fn literal(
        &mut self,
        value: f64,
        is_int: bool,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let out_of_range = |this: &mut Self, ty: Ty| {
            this.error(
                codes::LITERAL_RANGE,
                format!("the literal `{value}` does not fit in `{ty}`"),
                span,
            );
            error_expr(span)
        };
        match expected {
            Some(Ty::I32) if is_int => {
                if value < i32::MIN as f64 || value > i32::MAX as f64 {
                    return out_of_range(self, Ty::I32);
                }
                mk(ExprKind::Const(Const::I32(value as i32)), Ty::I32, span)
            }
            Some(Ty::I64) if is_int => {
                // 2^63 is the first value that does not fit.
                if value < -9.223_372_036_854_776e18 || value >= 9.223_372_036_854_776e18 {
                    return out_of_range(self, Ty::I64);
                }
                mk(ExprKind::Const(Const::I64(value as i64)), Ty::I64, span)
            }
            Some(Ty::U8) if is_int => {
                if !(0.0..=255.0).contains(&value) {
                    return out_of_range(self, Ty::U8);
                }
                mk(ExprKind::Const(Const::U8(value as u8)), Ty::U8, span)
            }
            Some(Ty::F32) => mk(ExprKind::Const(Const::F32(value as f32)), Ty::F32, span),
            Some(Ty::F64) => mk(ExprKind::Const(Const::F64(value)), Ty::F64, span),
            _ => mk(
                ExprKind::Const(Const::F64(value)),
                Ty::lit(Lit::num(value)),
                span,
            ),
        }
    }

    fn ident(&mut self, ctx: &mut FnCtx, id: &ast::Ident) -> hir::Expr {
        let span = id.span;
        match self.resolve_name(ctx, &id.name) {
            Some(Binding::Local { id: local, .. }) => {
                let missing_ok = std::mem::take(&mut self.ident_missing_ok);
                let ty = ctx.locals[local.0 as usize].ty;
                let e = mk(ExprKind::Load(Place::Local(local)), ty, span);
                if ctx.narrow.contains_key(&NKey::Unassigned(local)) {
                    self.error(
                        codes::UNINITIALIZED,
                        format!("`{}` is used before being assigned", id.name),
                        span,
                    );
                }

                match self.narrowed(ctx, &NKey::Local(local)) {
                    Some(t)
                        if !ctx.locals[local.0 as usize].boxed
                            || !ctx.closure_assigned.contains(&id.name) =>
                    {
                        self.narrow_expr(e, t)
                    }
                    // (Closures may assign it: checked when read, as a module
                    // variable is; read as declared where `undefined` is
                    // expected, `v ?? d`.)
                    Some(_) if missing_ok => e,
                    Some(t) => self.narrow_checked(e, t),
                    _ => e,
                }
            }
            Some(Binding::Captured(i)) => self.read_capture(ctx, i, span),
            Some(Binding::SelfFn) => match self.self_type(ctx) {
                Some(ty) => mk(ExprKind::Load(Place::Local(hir::LocalId(0))), ty, span),
                None => {
                    self.error(
                        codes::NEEDS_RETURN_TYPE,
                        format!(
                            "function `{}` needs an explicit return type to refer to itself",
                            id.name
                        ),
                        span,
                    );
                    error_expr(span)
                }
            },
            Some(b @ (Binding::Func(_) | Binding::Host(_))) => self.function_value(b, span),
            // (A name whose import failed, reported there.)
            Some(Binding::Global { id: global, .. })
                if self.globals[global.0 as usize].ty == Some(Ty::Error) =>
            {
                error_expr(span)
            }
            Some(Binding::Global { id: global, .. }) => {
                // (A `var` with a written type reads as `undefined` until its
                // declaration runs, as in JavaScript: `var kept: T | undefined
                // = kept`.)
                let hoisted = self.var_globals.contains(&global)
                    && self.globals[global.0 as usize].ty.is_some();
                if ctx.is_init
                    && !ctx.declared_globals[global.0 as usize]
                    && self.typeof_pending.is_empty()
                    && !hoisted
                {
                    self.error(
                        codes::UNINITIALIZED,
                        format!("`{}` is used before its declaration", id.name),
                        span,
                    );
                    return error_expr(span);
                }
                // (While the type of another global is found on demand, for
                // `typeof`: the globals its initializer reads too; in a
                // function checked before a constant's declaration: the
                // constant.)
                let known = self.globals[global.0 as usize].ty.or_else(|| {
                    if !self.typeof_pending.is_empty() {
                        self.global_type_on_demand(global, false)
                    } else if !ctx.is_init {
                        self.global_type_on_demand(global, true)
                    } else {
                        None
                    }
                });
                match known {
                    Some(ty) => {
                        let mut e = mk(ExprKind::Load(Place::Global(global)), ty, span);
                        if self.globals[global.0 as usize].maybe_unset {
                            e = mk(ExprKind::NonNull(Box::new(e)), ty, span);
                        }
                        let key = NKey::Global(global);
                        match self.narrowed(ctx, &key) {
                            Some(t) => self.narrow_path_read(ctx, &key, e, t),
                            None => e,
                        }
                    }
                    None => {
                        let decl = self.globals[global.0 as usize].span;
                        self.diags.push(
                            Diagnostic::error(
                                codes::NEEDS_RETURN_TYPE,
                                format!(
                                    "the type of `{}` is not known yet; add a type annotation",
                                    id.name
                                ),
                            )
                            .with_span(span)
                            .with_note(format!(
                                "`{}` is declared at offset {} without a type annotation",
                                id.name, decl.start
                            )),
                        );
                        error_expr(span)
                    }
                }
            }
            Some(Binding::Enum(_)) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "using enum `{}` itself as a value is not supported; use its members",
                        id.name
                    ),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Namespace(i)) if !self.module.namespaces[i].starts_with('#') => {
                self.namespace_value(ctx, i, None, span)
            }
            Some(Binding::Namespace(_) | Binding::HostNamespace(_)) => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!(
                        "using namespace `{}` itself as a value is not supported; use its members",
                        id.name
                    ),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Interface(_) | Binding::Alias(_) | Binding::HostClass(_)) => {
                self.error(
                    codes::UNRESOLVED_NAME,
                    format!("`{}` is a type, not a value", id.name),
                    span,
                );
                error_expr(span)
            }
            Some(Binding::Class(c)) => {
                let stmts = self.stage_class_captures_stmts(ctx, c, span);
                let val = self.class_as_value(c, span);
                if stmts.is_empty() {
                    val
                } else {
                    let ty = val.ty;
                    mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(val),
                        },
                        ty,
                        span,
                    )
                }
            }
            None if self.captured_by_class(ctx, &id.name, span).is_some() => {
                let e = self
                    .captured_by_class(ctx, &id.name, span)
                    .expect("capture");
                self.check_expr(ctx, &e, None)
            }
            None => match id.name.as_str() {
                "NaN" => mk(ExprKind::Const(Const::F64(f64::NAN)), Ty::F64, span),
                "Infinity" => mk(ExprKind::Const(Const::F64(f64::INFINITY)), Ty::F64, span),
                "undefined" => mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span),
                _ => {
                    self.error(
                        codes::UNRESOLVED_NAME,
                        format!("cannot find `{}` in this scope", id.name),
                        span,
                    );
                    error_expr(span)
                }
            },
        }
    }

    fn unary(
        &mut self,
        ctx: &mut FnCtx,
        op: ast::UnaryOp,
        expr: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        match op {
            ast::UnaryOp::Void => {
                let x = self.check_expr(ctx, expr, None);
                mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(x)],
                        value: Box::new(mk(
                            ExprKind::Const(hir::Const::Undefined),
                            Ty::Undefined,
                            span,
                        )),
                    },
                    Ty::Undefined,
                    span,
                )
            }
            ast::UnaryOp::TypeOf => {
                if self.is_global_this(ctx, expr) {
                    return mk(ExprKind::Const(Const::Str("object".into())), Ty::Str, span);
                }
                let x = self.check_maybe_missing(ctx, expr, None);
                self.type_of(x, span)
            }
            ast::UnaryOp::Delete => {
                let dict_target = match &expr.kind {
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
                if let Some((object, index, property)) = dict_target {
                    if self
                        .path_of(ctx, object)
                        .is_some_and(|(_, t)| t.dict_value().is_some())
                    {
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
                        return mk(
                            ExprKind::DictDelete {
                                dict: Box::new(dict),
                                key: Box::new(key),
                            },
                            Ty::Bool,
                            span,
                        );
                    }
                }
                if let ast::ExprKind::Member {
                    object,
                    property,
                    optional: false,
                } = &expr.kind
                {
                    let obj = self.check_expr(ctx, object, None);
                    if obj.ty == Ty::Error {
                        return error_expr(span);
                    }
                    // An optional (nullable) field is set to `undefined`.
                    let nullable_field = self.class_index(obj.ty).is_some_and(|c| {
                        self.classes[c]
                            .field(&property.name)
                            .is_some_and(|(_, f)| f.ty.is_nullable())
                    });
                    if nullable_field {
                        let assign = ast::Expr {
                            kind: ast::ExprKind::Assign {
                                op: None,
                                target: Box::new(expr.clone()),
                                value: Box::new(crate::destructure::name_expr("undefined", span)),
                            },
                            span,
                        };
                        let a = self.check_expr(ctx, &assign, None);
                        return mk(
                            ExprKind::Seq {
                                stmts: vec![hir::Stmt::Expr(a)],
                                value: Box::new(mk(
                                    ExprKind::Const(hir::Const::Bool(true)),
                                    Ty::Bool,
                                    span,
                                )),
                            },
                            Ty::Bool,
                            span,
                        );
                    }
                }
                self.diags.push(
                    Diagnostic::error(
                        codes::NOT_IMPLEMENTED,
                        "`delete` is only supported on dictionary entries and optional properties",
                    )
                    .with_span(span)
                    .with_help("for an optional property, assign `undefined` instead"),
                );
                error_expr(span)
            }
            ast::UnaryOp::Not => {
                let x = self.check_cond(ctx, expr);
                mk(
                    ExprKind::Unary {
                        op: UnOp::Not,
                        expr: Box::new(x),
                    },
                    Ty::Bool,
                    span,
                )
            }
            ast::UnaryOp::Plus => {
                let x = self.check_expr(ctx, expr, expected.filter(|t| t.is_numeric()));
                match x.ty {
                    t if t.is_numeric() || t == Ty::Error => x,
                    Ty::Str | Ty::Bool => mk(ExprKind::Convert(Box::new(x)), Ty::F64, span),
                    t => {
                        self.error(
                            codes::BAD_OPERANDS,
                            format!("unary `+` cannot be applied to `{t}`"),
                            span,
                        );
                        error_expr(span)
                    }
                }
            }
            ast::UnaryOp::Neg | ast::UnaryOp::BitNot => {
                let x = self.check_expr(ctx, expr, expected.filter(|t| t.is_numeric()));
                let sym = if op == ast::UnaryOp::Neg { "-" } else { "~" };
                let x = match self.operator_unary(sym, x, span) {
                    Ok(e) => return e,
                    Err(x) => x,
                };
                let ok = match op {
                    ast::UnaryOp::Neg => x.ty.is_numeric() && x.ty != Ty::U8,
                    _ => x.ty.is_integer() || x.ty == Ty::F64,
                };
                if x.ty == Ty::Error {
                    return x;
                }
                if !ok {
                    let sym = if op == ast::UnaryOp::Neg { "-" } else { "~" };
                    self.error(
                        codes::BAD_OPERANDS,
                        format!("unary `{sym}` cannot be applied to `{}`", x.ty),
                        span,
                    );
                    return error_expr(span);
                }
                let ty = x.ty;
                mk(
                    ExprKind::Unary {
                        op: if op == ast::UnaryOp::Neg {
                            UnOp::Neg
                        } else {
                            UnOp::BitNot
                        },
                        expr: Box::new(x),
                    },
                    ty,
                    span,
                )
            }
        }
    }

    /// Checks two operands so that a bare numeric literal takes the type of
    /// the other operand.
    fn check_pair(
        &mut self,
        ctx: &mut FnCtx,
        a: &ast::Expr,
        b: &ast::Expr,
        expected: Option<Ty>,
        keep_literals: bool,
    ) -> (hir::Expr, hir::Expr) {
        let hint = |t: Ty| {
            if t.is_numeric() {
                Some(t.repr())
            } else {
                expected
            }
        };
        if numeric_literal(a).is_some() && numeric_literal(b).is_none() {
            self.keep_literals = keep_literals;
            let rb = self.check_expr(ctx, b, expected);
            self.keep_literals = keep_literals;
            let ra = self.check_expr(ctx, a, hint(rb.ty));
            (ra, rb)
        } else {
            self.keep_literals = keep_literals;
            let ra = self.check_expr(ctx, a, expected);
            self.keep_literals = keep_literals;
            let rb = self.check_expr(ctx, b, hint(ra.ty));
            (ra, rb)
        }
    }

    /// Reports `a === b` where the literal types of the operands have no
    /// value in common (`"up" | "down"` and `"left"`): always false.
    fn no_overlap(&mut self, op: ast::BinaryOp, a: Ty, b: Ty, span: Span) {
        let lits = |t: Ty| match t.non_null().literals() {
            Some(l) if t.members().iter().all(|m| m.is_literal() || m.is_nullish()) => Some(l),
            _ => None,
        };
        let (Some((ba, va)), Some((bb, vb))) = (lits(a), lits(b)) else {
            return;
        };
        let nullish = |t: Ty| t.members().iter().any(|m| m.is_nullish());
        if ba != bb || va.iter().any(|v| vb.contains(v)) || (nullish(a) && nullish(b)) {
            return;
        }
        let always = if op.strict() == ast::BinaryOp::Eq {
            "false"
        } else {
            "true"
        };
        self.error(
            codes::TYPE_MISMATCH,
            format!("this comparison is always {always}: `{a}` and `{b}` have no value in common"),
            span,
        );
    }

    /// Brings two operands to a common type using implicit widening.
    #[allow(clippy::result_large_err)]
    pub(crate) fn unify(
        &mut self,
        a: hir::Expr,
        b: hir::Expr,
    ) -> Result<(hir::Expr, hir::Expr, Ty), (Ty, Ty)> {
        if a.ty == b.ty {
            let t = a.ty;
            return Ok((a, b, t));
        }
        if a.ty == Ty::Error || b.ty == Ty::Error {
            return Ok((a, b, Ty::Error));
        }
        // Literal types: their union when the representations agree
        // (`"up"` and `"down"`, `10` and `number`), otherwise their bases.
        let (wa, wb) = (a.ty.widened(), b.ty.widened());
        if wa != a.ty || wb != b.ty {
            // (A union with literal members holding the other value, `S |
            // false | null` and `S` for `p.s !== undefined ? p.s : {}`: that
            // union, its `false` not widened.)
            if b.ty.is_union() && wb != b.ty {
                if let Ok(a2) = self.coerce_to_union(a.clone(), b.ty) {
                    let t = b.ty;
                    return Ok((a2, b, t));
                }
            }
            if a.ty.is_union() && wa != a.ty {
                if let Ok(b2) = self.coerce_to_union(b.clone(), a.ty) {
                    let t = a.ty;
                    return Ok((a, b2, t));
                }
            }
            let (mut a, mut b) = (a, b);
            if wa == wb {
                let t = Ty::union([a.ty, b.ty]);
                a.ty = t;
                b.ty = t;
                return Ok((a, b, t));
            }
            // (Also with `null` / `undefined` on one side: `Kind` and
            // `Kind | undefined` give `Kind | undefined`.)
            // (And `undefined` with `Kind | undefined`: `kind &&
            // voices[kind]`.)
            let only_nullish = |t: Ty| t.non_null() == Ty::Never;
            if wa.non_null() == wb.non_null() || only_nullish(wa) || only_nullish(wb) {
                let t = Ty::union([a.ty, b.ty]);
                let a = self.coerce(a, t);
                let b = self.coerce(b, t);
                return Ok((a, b, t));
            }
            a.ty = wa;
            b.ty = wb;
            return self.unify(a, b);
        }
        if b.ty.is_union() || b.ty.is_nullish() {
            if let Ok(a2) = self.coerce_to_union(a.clone(), b.ty) {
                let t = b.ty;
                return Ok((a2, b, t));
            }
        }
        if a.ty.is_union() || a.ty.is_nullish() {
            if let Ok(b2) = self.coerce_to_union(b.clone(), a.ty) {
                let t = a.ty;
                return Ok((a, b2, t));
            }
        }
        if self.upcasts_to(a.ty, b.ty) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if self.upcasts_to(b.ty, a.ty) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        if b.ty.is_structural() && self.structural_mismatch(a.ty, b.ty) == Some(None) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if a.ty.is_structural() && self.structural_mismatch(b.ty, a.ty) == Some(None) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        if a.ty == Ty::Never {
            let t = b.ty;
            return Ok((a, b, t));
        }
        if b.ty == Ty::Never {
            let t = a.ty;
            return Ok((a, b, t));
        }
        if a.ty.widens_to(b.ty) {
            let t = b.ty;
            let a = self.coerce(a, t);
            return Ok((a, b, t));
        }
        if b.ty.widens_to(a.ty) {
            let t = a.ty;
            let b = self.coerce(b, t);
            return Ok((a, b, t));
        }
        Err((a.ty, b.ty))
    }

    /// `typeof x === tag`: decided from the type of `x` when it can be (no
    /// member or every member has the tag), a type test when one member of
    /// a union has it, otherwise a comparison of the run-time tag.
    fn typeof_test(&mut self, ctx: &mut FnCtx, x: &ast::Expr, tag: &str, span: Span) -> hir::Expr {
        let x = self.check_expr(ctx, x, None);
        let constant = |x: hir::Expr, b: bool| {
            mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(x)],
                    value: Box::new(mk(ExprKind::Const(Const::Bool(b)), Ty::Bool, span)),
                },
                Ty::Bool,
                span,
            )
        };
        if x.ty.is_union() && !x.ty.is_dynamic() {
            let members = x.ty.members();
            let matched: Vec<Ty> = members
                .iter()
                .copied()
                .filter(|&m| self.typeof_tag_of(m) == tag)
                .collect();
            if matched.is_empty() || matched.len() == members.len() {
                let all = !matched.is_empty();
                return self.static_typeof_test(x, all, tag, span);
            }
            let test = match matched[..] {
                [Ty::Str] => Some(hir::TypeTest::Str),
                [Ty::Undefined] => Some(hir::TypeTest::Undefined),
                [m] if m.is_numeric() || m == Ty::Bool => Some(hir::TypeTest::Prim(m)),
                _ => None,
            };
            if let Some(test) = test {
                return mk(
                    ExprKind::TypeTest {
                        expr: Box::new(x),
                        test,
                    },
                    Ty::Bool,
                    span,
                );
            }
        }
        if !x.ty.is_union() && !x.ty.is_dynamic() && !self.holds_strings(x.ty) {
            let all = self.typeof_tag_of(x.ty) == tag;
            return self.static_typeof_test(x, all, tag, span);
        }
        // (The tags a type test gives exactly, without making the string.)
        let test = match tag {
            "number" => Some(hir::TypeTest::Number),
            "string" => Some(hir::TypeTest::Str),
            "boolean" => Some(hir::TypeTest::Prim(Ty::Bool)),
            "undefined" => Some(hir::TypeTest::Undefined),
            _ => None,
        };
        if let Some(test) = test {
            return mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test,
                },
                Ty::Bool,
                span,
            );
        }
        let tag_of = self.type_of(x.clone(), span);
        if let Some(t) = const_str(&tag_of) {
            return constant(tag_of.clone(), t == tag);
        }
        let known = hir::TypeOfTag::ALL.into_iter().find(|t| t.name() == tag);
        if let Some(t) = known.filter(|_| x.ty.is_dynamic() || x.ty.is_union()) {
            return mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test: hir::TypeTest::TypeOf(t),
                },
                Ty::Bool,
                span,
            );
        }
        let lit = mk(ExprKind::Const(Const::Str(tag.into())), Ty::Str, span);
        mk(
            ExprKind::Compare {
                op: hir::CmpOp::Eq,
                lhs: Box::new(tag_of),
                rhs: Box::new(lit),
            },
            Ty::Bool,
            span,
        )
    }

    /// `typeof x === tag` where the type of `x` gives the tag (`all`: every
    /// value of the type has it; otherwise none has): still `undefined` /
    /// `null` when the slot holds them.
    fn static_typeof_test(&mut self, x: hir::Expr, all: bool, tag: &str, span: Span) -> hir::Expr {
        let missing = x.ty.holds_missing();
        let test = |x: hir::Expr, test: hir::TypeTest| {
            mk(
                ExprKind::TypeTest {
                    expr: Box::new(x),
                    test,
                },
                Ty::Bool,
                span,
            )
        };
        let not = |e: hir::Expr| {
            mk(
                ExprKind::Unary {
                    op: hir::UnOp::Not,
                    expr: Box::new(e),
                },
                Ty::Bool,
                span,
            )
        };
        match (missing, all, tag) {
            (true, _, "undefined") => test(x, hir::TypeTest::Undefined),
            // (`typeof null` is "object".)
            (true, true, "object") => not(test(x, hir::TypeTest::Undefined)),
            (true, true, _) => not(test(x, hir::TypeTest::Nullish)),
            (true, false, "object") => test(x, hir::TypeTest::Null),
            _ => mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(x)],
                    value: Box::new(mk(ExprKind::Const(Const::Bool(all)), Ty::Bool, span)),
                },
                Ty::Bool,
                span,
            ),
        }
    }

    fn binary(
        &mut self,
        ctx: &mut FnCtx,
        op: ast::BinaryOp,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expected = if op.is_comparison() {
            None
        } else {
            expected.filter(|t| t.is_numeric())
        };
        if op.is_equality() {
            let literal = match (nullish_literal(rhs), nullish_literal(lhs)) {
                (Some(t), _) => Some((lhs, t)),
                (None, Some(t)) => Some((rhs, t)),
                _ => None,
            };
            if let Some((other, lit)) = literal {
                return self.nullish_compare(ctx, other, lit, op, span);
            }
            let typeof_lit = match (&lhs.kind, &rhs.kind) {
                (
                    ast::ExprKind::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                    ast::ExprKind::Str(tag),
                )
                | (
                    ast::ExprKind::Str(tag),
                    ast::ExprKind::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                ) => Some((expr, tag)),
                _ => None,
            };
            if let Some((x, tag)) = typeof_lit {
                let test = self.typeof_test(ctx, x, tag, span);
                return if op.strict() == ast::BinaryOp::Eq {
                    test
                } else {
                    mk(
                        ExprKind::Unary {
                            op: hir::UnOp::Not,
                            expr: Box::new(test),
                        },
                        Ty::Bool,
                        span,
                    )
                };
            }
        }
        let loose = op != op.strict();
        let op = op.strict();
        if op == ast::BinaryOp::In {
            let dict = self.check_expr(ctx, rhs, None);
            let key = if dict.ty.dict_value().is_some() {
                self.check_dict_key(ctx, lhs)
            } else {
                self.check_expr_coerce(ctx, lhs, Ty::Str)
            };
            if dict.ty == Ty::Error {
                return error_expr(span);
            }
            if dict.ty.dict_value().is_some() {
                return mk(
                    ExprKind::DictHas {
                        dict: Box::new(dict),
                        key: Box::new(key),
                    },
                    Ty::Bool,
                    span,
                );
            }
            // An `any` or `object` value: looked up by name at run time
            // (`unknown` is an error, as in tsc).
            if dict.ty == Ty::Any || dict.ty == Ty::AnyObject {
                let any_obj = self.coerce(dict, Ty::Unknown);
                return self.intrinsic(
                    tsl_hir::Intrinsic::AnyHas,
                    vec![any_obj, key],
                    Ty::Bool,
                    span,
                );
            }
            // A literal key on a statically known object or union of objects.
            if let ast::ExprKind::Str(k) = &lhs.kind {
                if dict.ty.is_union() {
                    let members = dict.ty.members();
                    let all_always = members
                        .iter()
                        .all(|&m| self.type_has_prop(m, k) == crate::narrow::PropPresence::Always);
                    let all_never = members
                        .iter()
                        .all(|&m| self.type_has_prop(m, k) == crate::narrow::PropPresence::Never);
                    if all_always || all_never {
                        return mk(
                            ExprKind::Seq {
                                stmts: vec![hir::Stmt::Expr(dict)],
                                value: Box::new(mk(
                                    ExprKind::Const(hir::Const::Bool(all_always)),
                                    Ty::Bool,
                                    span,
                                )),
                            },
                            Ty::Bool,
                            span,
                        );
                    }
                    let any_obj = self.coerce(dict, Ty::Unknown);
                    return self.intrinsic(
                        tsl_hir::Intrinsic::AnyHas,
                        vec![any_obj, key],
                        Ty::Bool,
                        span,
                    );
                }
                // A property a class does not declare: a subclass or the
                // object's dynamic area may have it (design doc 11.17).
                if self.class_index(dict.ty).is_some()
                    && self.type_has_prop(dict.ty, k) != crate::narrow::PropPresence::Always
                {
                    self.perf(
                        codes::PERF_DYN_PROP,
                        format!(
                            "`{}` does not declare `{k}`; looked up by name at run time",
                            dict.ty.without_ext()
                        ),
                        span,
                        "declare the property in the class",
                    );
                    let any_obj = self.coerce(dict, Ty::Unknown);
                    return self.intrinsic(
                        tsl_hir::Intrinsic::AnyHas,
                        vec![any_obj, key],
                        Ty::Bool,
                        span,
                    );
                }
                if self.class_index(dict.ty).is_some() || self.members_of(dict.ty).is_some() {
                    let found =
                        self.type_has_prop(dict.ty, k) == crate::narrow::PropPresence::Always;
                    return mk(
                        ExprKind::Seq {
                            stmts: vec![hir::Stmt::Expr(dict)],
                            value: Box::new(mk(
                                ExprKind::Const(hir::Const::Bool(found)),
                                Ty::Bool,
                                span,
                            )),
                        },
                        Ty::Bool,
                        span,
                    );
                }
            }
            // A key computed at run time on an object with known fields:
            // compared with each field name.
            if !dict.ty.is_union() && key.ty == Ty::Str {
                if let Some(fields) = self.static_fields(dict.ty) {
                    let mut stmts = vec![hir::Stmt::Expr(dict)];
                    let k = self.bind_temp(ctx, key, &mut stmts);
                    let ex = |kind| ast::Expr { kind, span };
                    let test = fields
                        .into_iter()
                        .filter(|f| !crate::hidden_field(f))
                        .map(|f| {
                            ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Eq,
                                lhs: Box::new(k.clone()),
                                rhs: Box::new(ex(ast::ExprKind::Str(f))),
                            })
                        })
                        .reduce(|a, b| {
                            ex(ast::ExprKind::Logical {
                                op: ast::LogicalOp::Or,
                                lhs: Box::new(a),
                                rhs: Box::new(b),
                            })
                        })
                        .unwrap_or_else(|| ex(ast::ExprKind::Bool(false)));
                    let value = self.check_expr(ctx, &test, None);
                    return mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(value),
                        },
                        Ty::Bool,
                        span,
                    );
                }
            }
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "`in` on `{}` is not implemented yet (only dictionaries)",
                    dict.ty
                ),
                rhs.span,
            );
            return error_expr(span);
        }
        // (The operands of `===` keep their literal types for the check
        // that they can be equal.)
        let keep = op.is_equality();
        let (mut l, mut r) = self.check_pair(ctx, lhs, rhs, expected, keep);
        if keep {
            self.no_overlap(op, l.ty, r.ty, span);
            l.ty = l.ty.widened();
            r.ty = r.ty.widened();
        } else {
            // (Values of literal types, `"a" | "b"` declared so, are of
            // their base: `label + tone` concatenates.)
            for x in [&mut l, &mut r] {
                if x.ty.is_literal() {
                    x.ty = x.ty.repr();
                }
            }
        }
        // Equality of two compile-time constant strings (also `typeof x ===
        // "number"` with `x` of a static type): decided now.
        if op.is_equality() {
            if let (Some(a), Some(b)) = (const_str(&l), const_str(&r)) {
                let result = (a == b) == (op == ast::BinaryOp::Eq);
                let mut stmts = side_effects(l);
                stmts.extend(side_effects(r));
                return seq_const(stmts, hir::Const::Bool(result), Ty::Bool, span);
            }
        }
        // An operand of type `never` (unreachable code, e.g. a value
        // narrowed away): any operator applies, as in TypeScript.
        if l.ty == Ty::Never || r.ty == Ty::Never {
            let (value, ty) = if op.is_comparison() || op.is_equality() {
                (hir::Const::Bool(false), Ty::Bool)
            } else if op == ast::BinaryOp::Add && (l.ty == Ty::Str || r.ty == Ty::Str) {
                (hir::Const::Str(String::new()), Ty::Str)
            } else {
                (hir::Const::F64(0.0), Ty::F64)
            };
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(l), hir::Stmt::Expr(r)],
                    value: Box::new(mk(ExprKind::Const(value), ty, span)),
                },
                ty,
                span,
            );
        }
        if loose && l.ty.is_nullable() && r.ty.is_nullable() {
            return self.loose_eq(ctx, l, r, op == ast::BinaryOp::Eq, span);
        }
        // Otherwise `==` is `===` (no conversions, design doc 3.4).
        let (l, r) = if l.ty == Ty::Str || r.ty == Ty::Str {
            (l, r)
        } else {
            match self.operator_binary(op, l, r, span) {
                Ok(e) => return e,
                Err(pair) => pair,
            }
        };
        if op == ast::BinaryOp::Add && (l.ty == Ty::Str || r.ty == Ty::Str) {
            let mut parts = Vec::new();
            for x in [l, r] {
                let x = self.stringify(ctx, x);
                match x.kind {
                    ExprKind::Concat(inner) => parts.extend(inner),
                    _ => parts.push(x),
                }
            }
            return mk(ExprKind::Concat(parts), Ty::Str, span);
        }
        if l.ty.is_dynamic() || r.ty.is_dynamic() {
            return self.dynamic_binary(op, l, r, span);
        }
        self.numeric_binary_hir(op, l, r, span)
    }

    /// A binary operator on checked operands of static types (after
    /// strings, `never` and dynamic operands are handled).
    fn numeric_binary_hir(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        // (Each operand may be a string: TypeScript's comparable operands.)
        let both_strings = [l.ty, r.ty]
            .iter()
            .all(|t| t.members().iter().any(|m| m.widened() == Ty::Str));
        let (l, r, ty) = match self.unify(l, r) {
            Ok(v) => v,
            Err((a, b)) => {
                self.bad_operands(op, a, b, span);
                return error_expr(span);
            }
        };
        if ty == Ty::Error {
            return error_expr(span);
        }
        // (Interface values that may be strings compare those by content.)
        if matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne)
            && (ty.is_union() || self.holds_strings(ty))
        {
            return mk(
                ExprKind::ValueEq {
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                    equal: op == ast::BinaryOp::Eq,
                },
                Ty::Bool,
                span,
            );
        }
        if op.is_comparison() {
            let ordered = !matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne);
            let ok = ty.is_numeric()
                || ty == Ty::Str
                || (!ordered && (ty == Ty::Bool || ty.is_reference()));
            // `number | string` operands (`a[key] < b[key]`, TypeScript
            // allows comparable types): ordered as JavaScript orders them,
            // strings by their code units when both are, else as numbers.
            if !ok
                && ordered
                && both_strings
                && ty.is_union()
                && ty
                    .members()
                    .iter()
                    .all(|m| matches!(m.widened(), Ty::Str | Ty::F64))
            {
                use crate::prelude::PreludeFn;
                let (l, r) = (self.coerce(l, Ty::Unknown), self.coerce(r, Ty::Unknown));
                let c = self.call_prelude_fn_hir(PreludeFn::AnyCompare, &[], vec![l, r], span);
                let zero = mk(ExprKind::Const(Const::F64(0.0)), Ty::F64, span);
                return self.numeric_binary_hir(op, c, zero, span);
            }
            if !ok {
                self.bad_operands(op, ty, ty, span);
                return error_expr(span);
            }
            let op = match op {
                ast::BinaryOp::Eq => CmpOp::Eq,
                ast::BinaryOp::Ne => CmpOp::Ne,
                ast::BinaryOp::Lt => CmpOp::Lt,
                ast::BinaryOp::Le => CmpOp::Le,
                ast::BinaryOp::Gt => CmpOp::Gt,
                _ => CmpOp::Ge,
            };
            return mk(
                ExprKind::Compare {
                    op,
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                },
                Ty::Bool,
                span,
            );
        }
        let ok = if op.is_bitwise() {
            ty.is_integer() || ty == Ty::F64
        } else if op == ast::BinaryOp::Exp {
            ty.is_float()
        } else {
            ty.is_numeric()
        };
        if !ok {
            if op == ast::BinaryOp::Exp && ty.is_integer() {
                self.diags.push(
                    Diagnostic::error(
                        codes::BAD_OPERANDS,
                        format!("`**` is not defined for `{ty}`"),
                    )
                    .with_span(span)
                    .with_help("convert the operands to `number` with `f64(...)`"),
                );
            } else {
                self.bad_operands(op, ty, ty, span);
            }
            return error_expr(span);
        }
        let op = bin_op(op);
        mk(
            ExprKind::Binary {
                op,
                lhs: Box::new(l),
                rhs: Box::new(r),
            },
            ty,
            span,
        )
    }

    /// Converts an `unknown` value to a static type (an error: it must be
    /// narrowed).
    pub(crate) fn cast_dynamic(&mut self, e: hir::Expr, target: Ty) -> hir::Expr {
        // An `any` value converts with a check at run time (design doc
        // 11.17).
        if e.ty == Ty::Any && (self.castable(target) || target.non_null().is_structural()) {
            self.perf(
                codes::PERF_DYN_PROP,
                format!("`any` value checked and converted to `{target}` at run time"),
                e.span,
                "give the value a type",
            );
            // (Its objects, of no class with an itable for them, as a JSON
            // object: their properties read by name, checked when read.)
            self.open_dynamic_target(target, &mut Vec::new());
            return self.narrow_expr(e, target);
        }
        // A function type, or a union with one: through an adapter calling
        // the value at run time.
        if e.ty == Ty::Any {
            if let Some(f) = self.any_to_callable(target) {
                self.perf(
                    codes::PERF_DYN_PROP,
                    format!("`any` value checked and converted to `{target}` at run time"),
                    e.span,
                    "give the value a type",
                );
                let span = e.span;
                return mk(
                    ExprKind::Call {
                        func: f,
                        args: vec![e],
                    },
                    target,
                    span,
                );
            }
        }
        // An `object` for an object type with optional properties only:
        // read by name (see `open_fit`).
        let e = if e.ty == Ty::AnyObject {
            match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            }
        } else {
            e
        };
        if has_structural(target) {
            // A dynamic object has no fixed layout: it cannot become an
            // interface or object type without a copy (design doc 3.9).
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{}` cannot be used as `{target}`", e.ty),
                )
                .with_span(e.span)
                .with_help(
                    "for JSON, parse into the type (`JSON.parse<T>(text)`, or `JSON.parse(text)` where `T` is expected); for a class instance, narrow with `instanceof`",
                ),
            );
            return error_expr(e.span);
        }
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("a value of type `unknown` cannot be used as `{target}`"),
            )
            .with_span(e.span)
            .with_help("narrow it first, e.g. with `typeof` or `instanceof`"),
        );
        error_expr(e.span)
    }

    /// Opens (see `implicit_open`) the object types in `t`, the target of
    /// a conversion of an `any` value: in it, as array elements,
    /// dictionary values and union members, and in their properties.
    fn open_dynamic_target(&mut self, t: Ty, seen: &mut Vec<Ty>) {
        for m in t.flat().members() {
            if m.is_nullish() || m.signature().is_some() || seen.contains(&m) {
                continue;
            }
            seen.push(m);
            if let Some(e) = m.elem() {
                self.open_dynamic_target(e, seen);
            } else if let Some(es) = m.tuple_fields() {
                for x in es {
                    self.open_dynamic_target(x, seen);
                }
            } else if let Some(v) = m.dict_value() {
                self.open_dynamic_target(v, seen);
            } else if m.is_structural() {
                if !self.opened_ifaces.contains(&m) {
                    self.opened_ifaces.push(m);
                }
                let members = self.members_of(m).unwrap_or_default();
                for f in &members.fields {
                    self.open_dynamic_target(f.1, seen);
                }
                for g in members.methods.iter().filter(|g| g.0.starts_with("get#")) {
                    self.open_dynamic_target(g.2, seen);
                }
            }
        }
    }

    /// Reports a use of the dynamic layer (design doc 1.2.4).
    pub(crate) fn perf(&mut self, code: &'static str, message: String, span: Span, help: &str) {
        if self.module.prelude_files.contains(&span.file) {
            return;
        }
        let p1 = code.starts_with("TSL-P1");
        let mut d = if p1 {
            Diagnostic::info(code, message)
        } else {
            Diagnostic::warning(code, message)
        }
        .with_span(span)
        .with_note(if p1 {
            "cost: P1, a hash lookup"
        } else {
            "cost: P2, about 5-20x slower than typed code"
        });
        if self.in_loop {
            d = d.with_note("this is inside a loop");
        }
        if !help.is_empty() {
            d = d.with_help(help.to_string());
        }
        self.diags.push(d);
    }

    /// Checks a dictionary key (`string` or numeric key coerced to `string`).
    pub(crate) fn check_dict_key(&mut self, ctx: &mut FnCtx, key: &ast::Expr) -> hir::Expr {
        let k = self.check_expr(ctx, key, None);
        if k.ty == Ty::Error || k.ty == Ty::Str {
            return k;
        }
        if k.ty.is_numeric() {
            return self.stringify(ctx, k);
        }
        if k.ty.is_union()
            && k.ty
                .members()
                .iter()
                .all(|m| *m == Ty::Str || m.is_numeric())
        {
            return self.stringify(ctx, k);
        }
        self.coerce(k, Ty::Str)
    }

    /// `dict[key]` as `T | undefined`.
    /// `d[key]`: `T | undefined` (as with `noUncheckedIndexedAccess`; a
    /// value type such as `number` cannot hold `undefined`).
    fn dict_get(&mut self, dict: hir::Expr, key: hir::Expr, value: Ty, span: Span) -> hir::Expr {
        self.perf(codes::PERF_DICT, "dictionary lookup".into(), span, "");
        // The runtime gives `T | undefined`; the type is `T`, as in
        // TypeScript without `noUncheckedIndexedAccess` (a missing entry is
        // `undefined` in the representation of `T`). The extension types
        // (`i32`, ...) cannot hold it and keep `T | undefined`.
        let get = mk(
            ExprKind::DictGet {
                dict: Box::new(dict),
                key: Box::new(key),
            },
            Ty::union([value, Ty::Undefined]),
            span,
        );
        if !value.holds_missing() {
            return get;
        }
        self.narrow_expr(get, value)
    }

    /// A read of `dict[key]`: `T` as in TypeScript, a `TypeError` when the
    /// entry is missing (`T` values are never `undefined`); `T |
    /// undefined` where `undefined` is expected (`missing_ok`: `d[k] ?? x`,
    /// `if (d[k])`, `d[k] === undefined`, `d[k]?.p`).
    pub(crate) fn dict_read(
        &mut self,
        dict: hir::Expr,
        key: hir::Expr,
        value: Ty,
        missing_ok: bool,
        span: Span,
    ) -> hir::Expr {
        let got = self.dict_get(dict, key, value, span);
        if missing_ok || value.has_member(Ty::Undefined) {
            return got;
        }
        let ty = got.ty;
        let checked = mk(ExprKind::NonNull(Box::new(got)), ty, span);
        self.narrow_expr(checked, value)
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
        for a in args {
            self.check_expr(ctx, a, None);
        }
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

    /// The type of the closure being checked, referred to by its own name.
    fn self_type(&self, ctx: &mut FnCtx) -> Option<Ty> {
        ctx.self_used = true;
        ctx.self_name.as_ref().and_then(|(_, t)| *t)
    }

    /// `x as T` emits no instructions (design doc 11.14): it is accepted only
    /// when the implicit conversion to `T` keeps the value as it is
    /// (identity, a literal to its base, a class upcast, an object to an
    /// interface, a reference into a union of references). Downcasts are
    /// written as narrowing; conversions as calls (`i32(x)`).
    /// A function as one returning a narrower type (`item as () => User`
    /// for `() => Row`, `User` a member of `Row`), with the same parameters
    /// or subtypes of them with the same representation: a function calling
    /// it whose result is checked at run time (the narrowing `as` of the
    /// result, a `TypeError` when it is not of the type).
    /// `x`, a function, as one of type `target` taking more parameters
    /// (see `coerce`): a closure calling it with the first arguments.
    /// A function as one whose result is a wider type of another
    /// representation (`() => number` as `() => number | null`, `(): void`
    /// as `() => (() => void) | undefined`, as TypeScript allows): a
    /// function calling it and converting what it returns (`undefined` for
    /// a `void` one). (Also its own function when `x` is the same function,
    /// for a function with properties.)
    fn widened_return_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() > wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !wp
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
        {
            return None;
        }
        if hr == wr {
            return None;
        }
        let void = hr == Ty::Void || hr == Ty::Undefined;
        if void && !wr.has_member(Ty::Undefined) && !matches!(wr, Ty::Unknown | Ty::Any) {
            return None;
        }
        let span = x.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &w) in wp.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
            if let Some(&h) = hp.get(i) {
                let mut a = mk(
                    ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                    w,
                    span,
                );
                a.ty = h;
                args.push(a);
            }
        }
        let call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        let body = if void {
            let undefined = mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span);
            let (r, d) = self.speculate(|c| c.coerce(undefined, wr));
            if d.has_errors() {
                return None;
            }
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(Some(r))]
        } else {
            let (r, d) = self.speculate(|c| c.coerce(call, wr));
            if d.has_errors() || r.ty != wr {
                return None;
            }
            vec![hir::Stmt::Return(Some(r))]
        };
        let name = "<wider result>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    /// The dictionary type of `t`: itself, or its one dictionary member
    /// (`Record<string, V> | null`) with no other object types.
    pub(crate) fn dict_member(t: Ty) -> Option<Ty> {
        let dicts: Vec<Ty> = t
            .members()
            .into_iter()
            .filter(|m| m.dict_value().is_some())
            .collect();
        match dicts[..] {
            [d] if !t.members().iter().any(|m| m.is_structural()) => Some(d),
            _ => None,
        }
    }

    /// `x`, of an object type whose properties all convert to `dict`'s
    /// value type, as a new dictionary of them (by a synthesized function
    /// `<dictionary of>(o)`).
    fn dict_copy(&mut self, x: &hir::Expr, dict: Ty) -> Option<hir::Expr> {
        let v = dict.dict_value()?;
        let from = x.ty;
        let members = self.members_of(from)?;
        if members.methods.iter().any(|m| !m.0.starts_with("get#")) {
            return None;
        }
        let fields = self.fields_of(from)?;
        if !fields.iter().all(|(_, t)| self.can_coerce_to(*t, v)) {
            return None;
        }
        let span = x.span;
        let mut entries = Vec::new();
        for (n, _) in &fields {
            let o = mk(ExprKind::Load(Place::Local(hir::LocalId(0))), from, span);
            let name = ast::Ident {
                name: n.clone(),
                span,
            };
            let read = self.iface_field_read(o, &name, span)?;
            let (r, d) = self.speculate(|c| c.coerce(read, v));
            if d.has_errors() {
                return None;
            }
            entries.push((n.clone(), r));
        }
        let body = vec![hir::Stmt::Return(Some(mk(
            ExprKind::DictNew(entries),
            dict,
            span,
        )))];
        let name = "<dictionary of>".to_string();
        let f = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: vec![from],
            ret: Some(dict),
            hir: Some(hir::Function {
                name,
                params: vec![hir::LocalId(0)],
                ret: dict,
                locals: vec![hir::Local {
                    name: "<o>".into(),
                    ty: from,
                    boxed: false,
                }],
                body,
                span,
                captures: None,
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Call {
                func: f,
                args: vec![x.clone()],
            },
            dict,
            span,
        ))
    }

    fn fewer_params_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() >= wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !(hr == wr || wr == Ty::Void || self.same_repr_subtype(hr, wr))
            || !wp
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let span = x.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &w) in wp.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
            if let Some(&h) = hp.get(i) {
                let mut a = mk(
                    ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                    w,
                    span,
                );
                a.ty = h;
                args.push(a);
            }
        }
        let mut call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        let body = if wr == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            call.ty = wr;
            vec![hir::Stmt::Return(Some(call))]
        };
        let name = "<fewer parameters>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    /// The function converting an `any` value to `target`, a function type
    /// or a union with one function member whose other members `any`
    /// converts to: a function value becomes a closure of the type calling
    /// it at run time (its arguments as `any`, its result checked); other
    /// values convert to the other members (a `TypeError` when none fits).
    pub(crate) fn any_to_callable(&mut self, target: Ty) -> Option<hir::FuncId> {
        if let Some(&f) = self.any_casts.get(&target) {
            return Some(f);
        }
        let members = target.flat().members();
        let (fns, rest): (Vec<Ty>, Vec<Ty>) = members
            .into_iter()
            .partition(|m| m.signature().is_some() && !m.is_structural());
        let [fty] = fns[..] else {
            return None;
        };
        if fty.has_rest() {
            return None;
        }
        let rest = Ty::union(rest);
        if rest != Ty::Never && !(self.castable(rest) || rest.non_null().is_structural()) {
            return None;
        }
        let span = Span::default();
        let name = format!("<any as {target}>");
        // Reserved first: the result of the function type may be `target`.
        let id = self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: vec![Ty::Any],
            ret: Some(target),
            hir: None,
            this_class: None,
            class_scope: None,
        });
        self.any_casts.insert(target, id);
        let opened_before = self.opened_ifaces.len();
        let value = || mk(ExprKind::Load(Place::Local(hir::LocalId(0))), Ty::Any, span);
        let adapter = self.any_fn_adapter(value(), fty);
        // (A function made as one of the type is itself.)
        let same = mk(
            ExprKind::Seq {
                stmts: Vec::new(),
                value: Box::new(value()),
            },
            fty,
            span,
        );
        let adapter = mk(
            ExprKind::Cond {
                cond: Box::new(mk(
                    ExprKind::TypeTest {
                        expr: Box::new(value()),
                        test: hir::TypeTest::FnType(fty),
                    },
                    Ty::Bool,
                    span,
                )),
                then: Box::new(same),
                else_: Box::new(adapter),
            },
            fty,
            span,
        );
        let result = if rest == Ty::Never {
            adapter
        } else {
            let other = self.cast_dynamic(value(), rest);
            // (Wrapped: a conversion that only retypes keeps the cast's own
            // type.)
            let ty = other.ty;
            let other = mk(
                ExprKind::Seq {
                    stmts: Vec::new(),
                    value: Box::new(other),
                },
                ty,
                span,
            );
            let other = self.coerce(other, target);
            let adapter = self.coerce(adapter, target);
            mk(
                ExprKind::Cond {
                    cond: Box::new(mk(
                        ExprKind::TypeTest {
                            expr: Box::new(value()),
                            test: hir::TypeTest::Function,
                        },
                        Ty::Bool,
                        span,
                    )),
                    then: Box::new(adapter),
                    else_: Box::new(other),
                },
                target,
                span,
            )
        };
        self.funcs[id.0 as usize].hir = Some(hir::Function {
            name,
            params: vec![hir::LocalId(0)],
            ret: target,
            locals: vec![hir::Local {
                name: "<value>".into(),
                ty: Ty::Any,
                boxed: false,
            }],
            body: vec![hir::Stmt::Return(Some(result))],
            span,
            captures: None,
        });
        let opened: Vec<Ty> =
            self.opened_ifaces[opened_before.min(self.opened_ifaces.len())..].to_vec();
        self.sticky_opened.extend(opened);
        Some(id)
    }

    /// `x`, a function, as one of type `target` taking its last parameters
    /// as `...args: any[]` (`setTimeout`'s callback, as TypeScript allows):
    /// a closure calling it with the arguments, each checked and converted
    /// to its parameter's type (`undefined` for those not passed).
    /// A function taking its arguments as `...args: any[]` (an overload
    /// implementation, `readdir(...args: any[]): Promise<any>`) as one
    /// taking fixed parameters (`(path: string, options?: O) =>
    /// Promise<unknown>`): a function passing them as the rest, its result
    /// converted.
    fn spread_rest_any_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let rest_ty = *hp.last()?;
        let elem = rest_ty.elem().filter(|e| e.is_dynamic())?;
        let fixed = hp.len() - 1;
        if !x.ty.has_rest()
            || target.has_rest()
            || wp.len() < fixed
            || !wp[..fixed]
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let span = x.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        for (i, &w) in wp.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
        }
        let load = |i: usize| {
            mk(
                ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                wp[i],
                span,
            )
        };
        let mut args = Vec::new();
        for (i, &h) in hp[..fixed].iter().enumerate() {
            let mut a = load(i);
            a.ty = h;
            args.push(a);
        }
        let mut items = Vec::new();
        for i in fixed..wp.len() {
            let (y, d) = self.speculate(|c| c.coerce(load(i), elem));
            if d.has_errors() {
                return None;
            }
            items.push(y);
        }
        args.push(mk(ExprKind::ArrayLit(items), rest_ty, span));
        let call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        let body = if wr == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            let (r, d) = self.speculate(|c| c.coerce(call, wr));
            if d.has_errors() {
                return None;
            }
            vec![hir::Stmt::Return(Some(r))]
        };
        let name = "<into rest any parameters>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    fn rest_any_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let rest_ty = *wp.last()?;
        let fixed = wp.len() - 1;
        if !target.has_rest()
            || x.ty.has_rest()
            || !rest_ty.elem().is_some_and(|e| e.is_dynamic())
            || hp.len() < fixed
            || !(hr == wr || wr == Ty::Void || wr.is_dynamic() || self.same_repr_subtype(hr, wr))
            || !wp[..fixed]
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let elem = rest_ty.elem().expect("an array type");
        let span = x.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        for (i, &w) in wp.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
        }
        let rest_local = hir::LocalId(fixed as u32 + 1);
        let mut args = Vec::new();
        for (i, &h) in hp.iter().enumerate() {
            if i < fixed {
                let mut a = mk(
                    ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                    wp[i],
                    span,
                );
                a.ty = h;
                args.push(a);
                continue;
            }
            let item = mk(
                ExprKind::Load(Place::Elem {
                    array: Box::new(mk(ExprKind::Load(Place::Local(rest_local)), rest_ty, span)),
                    index: Box::new(mk(
                        ExprKind::Const(Const::F64((i - fixed) as f64)),
                        Ty::F64,
                        span,
                    )),
                }),
                elem,
                span,
            );
            args.push(if h.is_dynamic() {
                self.coerce(item, h)
            } else {
                let (y, d) = self.speculate(|c| c.cast_dynamic(item, h));
                if d.has_errors() {
                    return None;
                }
                y
            });
        }
        let mut call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        // (A result as `unknown` / `any`: converted; `void` as `undefined`.)
        let body = if wr == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else if hr == wr || self.same_repr_subtype(hr, wr) {
            call.ty = wr;
            vec![hir::Stmt::Return(Some(call))]
        } else if hr == Ty::Void {
            let u = mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span);
            vec![
                hir::Stmt::Expr(call),
                hir::Stmt::Return(Some(self.coerce(u, wr))),
            ]
        } else {
            vec![hir::Stmt::Return(Some(self.coerce(call, wr)))]
        };
        let name = "<rest any parameters>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    /// The function converting a value of `from`, a function type and
    /// `null` / `undefined`, to `target`, another function type (adapted,
    /// see `coerce`) and those: `None` when `from` is not such a union or
    /// the function does not convert.
    fn optional_callback_adapter(&mut self, from: Ty, target: Ty) -> Option<hir::FuncId> {
        if !from.is_union() || target.is_dynamic() || from == target {
            return None;
        }
        let members = from.members();
        let (fns, rest): (Vec<Ty>, Vec<Ty>) = members.iter().partition(|m| m.signature().is_some());
        let [f] = fns[..] else {
            return None;
        };
        let targets = target.members();
        if targets.contains(&f)
            || !rest.iter().all(|m| m.is_nullish() && targets.contains(m))
            || !targets.iter().any(|m| m.signature().is_some())
        {
            return None;
        }
        let span = Span::default();
        let value = |ty| mk(ExprKind::Load(Place::Local(hir::LocalId(0))), ty, span);
        let (then, diags) = self.speculate(|c| c.coerce(value(f), target));
        if diags.has_errors() {
            return None;
        }
        let nullish = Ty::union(rest);
        let other = mk(
            ExprKind::Seq {
                stmts: Vec::new(),
                value: Box::new(value(from)),
            },
            from,
            span,
        );
        let other = self.narrow_expr(other, nullish);
        let other = self.coerce(other, target);
        let body = mk(
            ExprKind::Cond {
                cond: Box::new(mk(
                    ExprKind::TypeTest {
                        expr: Box::new(value(from)),
                        test: hir::TypeTest::Function,
                    },
                    Ty::Bool,
                    span,
                )),
                then: Box::new(then),
                else_: Box::new(other),
            },
            target,
            span,
        );
        let name = format!("<{from} as {target}>");
        Some(self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: vec![from],
            ret: Some(target),
            hir: Some(hir::Function {
                name,
                params: vec![hir::LocalId(0)],
                ret: target,
                locals: vec![hir::Local {
                    name: "<value>".into(),
                    ty: from,
                    boxed: false,
                }],
                body: vec![hir::Stmt::Return(Some(body))],
                span,
                captures: None,
            }),
            this_class: None,
            class_scope: None,
        }))
    }

    /// A closure of function type `fty` calling `f` (an `any` value) at
    /// run time: its arguments as `any`, its result converted to the
    /// type's.
    fn any_fn_adapter(&mut self, f: hir::Expr, fty: Ty) -> hir::Expr {
        let (params, ret) = fty.signature().expect("a function type");
        let span = f.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: fty,
            boxed: false,
        }];
        let mut args = vec![mk(ExprKind::Load(Place::Capture(0)), Ty::Any, span)];
        for (i, &p) in params.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: p,
                boxed: false,
            });
            args.push(mk(
                ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                p,
                span,
            ));
        }
        let call = self.any_prim(hir::InstPrim::ReflectApply, args, span);
        let body = if ret == Ty::Void || ret == Ty::Undefined {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            let result = if ret == Ty::Any || ret == Ty::Unknown {
                self.coerce(call, ret)
            } else {
                self.cast_dynamic(call, ret)
            };
            vec![hir::Stmt::Return(Some(result))]
        };
        let name = format!("<any as {fty}>");
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: params.clone(),
            ret: Some(ret),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: Ty::Any,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        mk(
            ExprKind::Closure {
                func: w,
                captures: vec![f],
            },
            fty,
            span,
        )
    }

    /// `x`, a function with `any` (or `unknown`) parameters or result, as
    /// one of type `target` (`(e: any) => void` as `(e: KeyEvent) => void`,
    /// as TypeScript allows): a closure calling it with its arguments as
    /// `any`, its `any` result checked and converted to `target`'s.
    fn dynamic_params_adapter(&mut self, x: &hir::Expr, target: Ty) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        let dynamic_param = |w: Ty, h: Ty| h.is_dynamic() && w != h;
        let dynamic_ret = hr.is_dynamic() && wr != hr && wr != Ty::Void;
        if hp.len() > wp.len()
            || x.ty.has_rest()
            || target.has_rest()
            || !(wp.iter().zip(&hp).any(|(&w, &h)| dynamic_param(w, h)) || dynamic_ret)
            || !(hr == wr || wr == Ty::Void || hr.is_dynamic() || self.same_repr_subtype(hr, wr))
            || !wp
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || h.is_dynamic() || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let span = x.span;
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &w) in wp.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
            let Some(&h) = hp.get(i) else {
                continue;
            };
            let a = mk(
                ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                w,
                span,
            );
            args.push(if h.is_dynamic() {
                self.coerce(a, h)
            } else {
                let mut a = a;
                a.ty = h;
                a
            });
        }
        let mut call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        let body = if wr == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else if hr.is_dynamic() && hr != wr {
            vec![hir::Stmt::Return(Some(self.cast_dynamic(call, wr)))]
        } else {
            call.ty = wr;
            vec![hir::Stmt::Return(Some(call))]
        };
        let name = "<any parameters>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    pub(crate) fn fn_downcast(
        &mut self,
        x: &hir::Expr,
        target: Ty,
        span: Span,
    ) -> Option<hir::Expr> {
        let (hp, hr) = x.ty.signature()?;
        let (wp, wr) = target.signature()?;
        if hp.len() != wp.len()
            || x.ty.has_rest() != target.has_rest()
            || hr == wr
            || !wp
                .iter()
                .zip(&hp)
                .all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
        {
            return None;
        }
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: target,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, (&w, &h)) in wp.iter().zip(&hp).enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty: w,
                boxed: false,
            });
            let mut a = mk(
                ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                w,
                span,
            );
            a.ty = h;
            args.push(a);
        }
        let call = mk(
            ExprKind::CallClosure {
                callee: Box::new(mk(ExprKind::Load(Place::Capture(0)), x.ty, span)),
                args,
            },
            hr,
            span,
        );
        let (y, d) = self.speculate(|c| c.narrow_checked(call.clone(), wr));
        let checked = matches!(y.kind, ExprKind::CheckedCast(_) | ExprKind::NonNull(_))
            || matches!(&y.kind, ExprKind::UnboxValue(inner) if matches!(inner.kind, ExprKind::NonNull(_)));
        if d.has_errors() || y.ty != wr || !checked {
            return None;
        }
        let body = crate::return_call(y, wr);
        let name = "<as>".to_string();
        let w = hir::FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params: wp.clone(),
            ret: Some(wr),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret: wr,
                locals,
                body,
                span,
                captures: Some(vec![hir::Capture {
                    ty: x.ty,
                    boxed: false,
                }]),
            }),
            this_class: None,
            class_scope: None,
        });
        Some(mk(
            ExprKind::Closure {
                func: w,
                captures: vec![x.clone()],
            },
            target,
            span,
        ))
    }

    pub(crate) fn as_cast(&mut self, x: hir::Expr, target: Ty, span: Span) -> hir::Expr {
        if x.ty == Ty::Error || target == Ty::Error {
            return error_expr(span);
        }
        if x.ty == target {
            return x;
        }
        let from = x.ty;
        // To literal types of the value's (`m[2] as "class" | "interface"`,
        // `Object.keys(o) as K[]`): the same representation, the values
        // are not checked (as in TypeScript).
        if literal_narrowing(from, target) {
            let mut x = x;
            x.ty = target;
            return x;
        }
        let mark = self.diags.len();
        let y = self.coerce(x.clone(), target);
        let converted = self
            .diags
            .iter()
            .skip(mark)
            .any(|d| d.severity == Severity::Error);
        self.diags.truncate(mark);
        if !converted && same_value(&x, &y) {
            return y;
        }
        // A class instance as an object type with optional properties the
        // class does not declare (`err as { code?: string }`): they are
        // read from the object's dynamic area (design doc 11.17).
        if let Some(missing) = self.open_conversion(from, target) {
            let mut list = missing
                .iter()
                .take(4)
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if missing.len() > 4 {
                list.push_str(&format!(" and {} more", missing.len() - 4));
            }
            if from.class().is_some() {
                self.perf(
                    codes::PERF_DYN_PROP,
                    format!(
                        "`{from}` does not declare {list} of `{target}`; read by name from the object at run time"
                    ),
                    span,
                    "declare the properties in the class, or narrow to a class that has them",
                );
            } else {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "an object without {list} used as `{target}`: its properties are read by name at run time"
                    ),
                    span,
                    "build the object with all of its properties",
                );
            }
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // A downcast (`height as number` for `number | string | undefined`,
        // `data as string` for `unknown`, `animal as Dog`): checked at run
        // time, a `TypeError` when the value is not of the type (TypeScript
        // does not check).
        let downcast = from.is_dynamic()
            || target.members().iter().all(|&t| {
                from.members().iter().any(|&m| {
                    t == m
                        || t.lit_within(m)
                        || self.same_repr_subtype(t, m)
                        || self.upcasts_to(t, m)
                })
            });
        if downcast && !target.is_dynamic() {
            let (y, d) = self.speculate(|c| c.narrow_checked(x.clone(), target));
            let checked = |e: &hir::Expr| match &e.kind {
                ExprKind::CheckedCast(_) | ExprKind::NonNull(_) => true,
                ExprKind::UnboxValue(inner) => matches!(inner.kind, ExprKind::NonNull(_)),
                _ => false,
            };
            if !d.has_errors() && y.ty == target && checked(&y) {
                return y;
            }
        }
        if let Some(w) = self.fn_downcast(&x, target, span) {
            return w;
        }
        // `unknown` or `any` as a function type (`ctx.get(key) as () => T`):
        // as `any` is converted, through an adapter checking what it
        // returns (a value of `unknown` is one of `any`).
        if from.is_dynamic() && target.members().iter().any(|t| t.signature().is_some()) {
            let mut a = x.clone();
            a.ty = Ty::Any;
            let (y, d) = self.speculate(|c| c.coerce(a, target));
            if !d.has_errors() && y.ty == target {
                return y;
            }
        }
        // An object type as one with properties of narrower types (`items as
        // Item<"bold" | "italic">[]` for `Item<"bold" | "italic" | "link">[]`):
        // the target read by name, its properties checked when read.
        if let Some(opened) = self.struct_narrowing(from, target) {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!(
                    "`{from}` used as `{target}`: its properties are read by name at run time, checked when read"
                ),
                span,
                "build the objects with the narrower types",
            );
            for t in opened {
                if !self.opened_ifaces.contains(&t) {
                    self.opened_ifaces.push(t);
                }
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // A union of object types as an object type some of its members
        // convert to (`row as { title: string }` for `{ week: number } |
        // { title: string; detail: string }`, as TypeScript allows): the
        // target read by name, its properties checked when read
        // (`undefined` for a member without them).
        if self.union_open(from, target) {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!("`{from}` used as `{target}`: its properties are read by name at run time"),
                span,
                "narrow the value first (`in`, a discriminant)",
            );
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        let mut diag = Diagnostic::error(
            codes::TYPE_MISMATCH,
            format!("cannot convert `{from}` to `{target}` with `as`"),
        )
        .with_span(span)
        .with_note("`as` never converts the value: it changes the static type, or narrows to a type checked at run time (a union member, a subclass)");
        if !converted {
            diag = diag.with_help(format!(
                "the conversion changes the value's representation; write it out instead of `as` (e.g. `{target}(x)` for numbers), or assign to a `{target}` variable"
            ));
        } else if from.is_numeric() && target.is_numeric() {
            diag = diag.with_help(format!("convert numbers explicitly, e.g. `{target}(x)`"));
        } else if from.is_dynamic() || self.may_overlap(from, target.non_null()) {
            diag = diag.with_help("narrow the value instead, e.g. with `instanceof` or `typeof`");
        }
        self.diags.push(diag);
        error_expr(span)
    }

    /// Object type (or array of such, or with `null` / `undefined`)
    /// `target` when it has properties of object type `from` with narrower
    /// types (of their values, checked when read; object types and arrays
    /// of them likewise), or optional ones `from` lacks (`undefined`); the
    /// object types read by name. (`from` may have other properties.)
    fn struct_narrowing(&mut self, from: Ty, target: Ty) -> Option<Vec<Ty>> {
        let mut out = Vec::new();
        self.struct_narrowing_in(from, target, &mut out, &mut Vec::new())?;
        (!out.is_empty()).then_some(out)
    }

    fn struct_narrowing_in(
        &mut self,
        from: Ty,
        target: Ty,
        out: &mut Vec<Ty>,
        seen: &mut Vec<(Ty, Ty)>,
    ) -> Option<()> {
        if from == target {
            return Some(());
        }
        // (`null` / `undefined` pass through.)
        let (f, t) = (from.non_null(), target.non_null());
        if (f != from || t != target) && f != Ty::Never && t != Ty::Never {
            return self.struct_narrowing_in(f, t, out, seen);
        }
        if let (Some(f), Some(t)) = (from.elem(), target.elem()) {
            if from.is_readonly_array() && !target.is_readonly_array() {
                return None;
            }
            return self.struct_narrowing_in(f, t, out, seen);
        }
        if from.is_union() || target.is_union() || !from.is_structural() || !target.is_structural()
        {
            return None;
        }
        if from.elem().is_some()
            || target.elem().is_some()
            || from.tuple_array().is_some()
            || target.tuple_array().is_some()
        {
            return None;
        }
        if seen.contains(&(from, target)) {
            return Some(());
        }
        let have = self.members_of(from)?;
        let want = self.members_of(target)?;
        if want.ctor.is_some() || !want.generic.is_empty() {
            return None;
        }
        // (Properties, and accessors: the names of a class's somewhere.)
        let mut pairs = Vec::new();
        for (n, u, _) in &want.fields {
            match have.fields.iter().find(|f| f.0 == *n) {
                Some(f) => pairs.push((*u, f.1)),
                // (Lacking an optional one: read as `undefined`.)
                None if u.has_member(Ty::Undefined) && self.castable(*u) => {}
                None => return None,
            }
        }
        for (n, ps, r) in &want.methods {
            let m = have.methods.iter().find(|m| m.0 == *n)?;
            if n.starts_with("get#") && ps.is_empty() && m.1.is_empty() {
                pairs.push((*r, m.2));
            } else if !(n.starts_with("set#") && ps.len() == 1 && m.1.len() == 1 && *r == m.2) {
                return None;
            }
        }
        seen.push((from, target));
        let fits = pairs.into_iter().all(|(u, t)| {
            if u == t {
                return true;
            }
            // (A narrower union: `string | undefined` of `string | null |
            // undefined`.)
            let within = u.members().iter().all(|m| {
                t.members()
                    .iter()
                    .any(|n| m == n || m.lit_within(*n) || literal_narrowing(*n, *m))
            });
            if (within || u.lit_within(t) || literal_narrowing(t, u)) && self.castable(u) {
                return true;
            }
            self.struct_narrowing_in(t, u, out, seen).is_some()
        });
        seen.pop();
        if !fits {
            return None;
        }
        if !out.contains(&target) {
            out.push(target);
        }
        Some(())
    }

    /// The optional properties of object type `target` that class type
    /// `from` does not declare, when it matches `target` otherwise (as in
    /// TypeScript, where such a class is assignable to `target`); `None`
    /// when it does not match or declares them all.
    /// A value of object type `from` used where object type or interface
    /// `target` is expected, `target` having optional properties `from`
    /// lacks (`{ stiffness: number }` for `{ stiffness?: number; mass?:
    /// number }`, as TypeScript allows): the value as it is, the missing
    /// properties read by name at run time (P2005, design doc 11.17).
    /// Properties holding such objects are checked the same way. `None`
    /// (and nothing reported) when it does not fit.
    pub(crate) fn implicit_open(
        &mut self,
        e: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        crate::prof("implicit_open", || self.implicit_open_(e, target))
    }

    fn implicit_open_(&mut self, e: hir::Expr, target: Ty) -> Result<hir::Expr, hir::Expr> {
        if self.no_implicit_open {
            return Err(e);
        }
        let mut missing = Vec::new();
        let mut opened = Vec::new();
        if !self.open_fit(e.ty, target, &mut missing, &mut opened, 0) || opened.is_empty() {
            return Err(e);
        }
        let mut list = missing
            .iter()
            .take(4)
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if missing.len() > 4 {
            list.push_str(&format!(" and {} more", missing.len() - 4));
        }
        let what = if missing.is_empty() {
            format!("an object of type `{}`", e.ty)
        } else {
            format!("an object without {list}")
        };
        self.perf(
            codes::PERF_OPEN_IFACE,
            format!("{what} used as `{target}`: its properties are read by name at run time"),
            e.span,
            "build the object with all of its properties",
        );
        for t in opened {
            if !self.opened_ifaces.contains(&t) {
                self.opened_ifaces.push(t);
            }
        }
        let mut e = e;
        e.ty = target;
        Ok(e)
    }

    /// Whether a value of type `from` can be used as `target` as it is,
    /// reading properties of object types it lacks by name (see
    /// `implicit_open`): those properties go to `missing`, the target
    /// types read that way to `opened`.
    fn open_fit(
        &mut self,
        from: Ty,
        target: Ty,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        if from == target || self.same_repr_subtype(from, target) {
            return true;
        }
        if depth > 16 {
            return false;
        }
        // (A union with a recursive alias among its members, `Item | null`
        // in `Item`'s definition: as the union of their members.)
        let (ff, tf) = (from.flat(), target.flat());
        if ff != from || tf != target {
            return self.open_fit(ff, tf, missing, opened, depth);
        }
        // `S | undefined` for `T | null | undefined`: `S` for `T`.
        if from.is_nullable() && target.is_nullable() && depth > 0 {
            let covered = from
                .members()
                .iter()
                .filter(|m| m.is_nullish())
                .all(|m| target.members().contains(m));
            if covered && from.non_null() != from {
                return self.open_fit(from.non_null(), target, missing, opened, depth);
            }
        }
        // A property of an object type for a dictionary (`nodes: { a:
        // string }` for `nodes?: Record<string, string> | null`): read by
        // name, so copied into a dictionary when read.
        if depth > 0 && matches!(from.kind_ref(), hir::TyKind::Object(_)) {
            if let Some(v) = Self::dict_member(target).and_then(|d| d.dict_value()) {
                let methods = self.members_of(from).map(|m| m.methods.clone());
                // (Accessor pairs too: a name used for an accessor anywhere is
                // one on every object type.)
                return methods.is_some_and(|ms| {
                    ms.iter()
                        .all(|m| m.0.starts_with("get#") || m.0.starts_with("set#"))
                }) && self
                    .fields_of(from)
                    .is_some_and(|fs| fs.iter().all(|(_, t)| self.can_coerce_to(*t, v)));
            }
        }
        // Arrays of such objects (`J[]` for `DocNode[]`), their elements
        // read as the target's (written ones checked, as for any array
        // used as one of a supertype's); a `readonly` one passed as such.
        // (A tuple of them too, and of `string | T[]` the array type.)
        if depth > 0 || target.is_readonly_array() {
            let from_arr = from.tuple_array().unwrap_or(from);
            let tn = target.non_null();
            let tarr = match tn
                .members()
                .into_iter()
                .filter(|m| m.elem().is_some())
                .collect::<Vec<_>>()[..]
            {
                [t] if tn.is_union() && from_arr.elem().is_some() => t,
                _ => tn,
            };
            if let (Some(a), Some(b)) = (from_arr.elem(), tarr.elem()) {
                if tarr.is_union() {
                    return false;
                }
                let same_kind = !from_arr.is_readonly_array() || tarr.is_readonly_array();
                return same_kind
                    && a.members().iter().all(|m| m.is_structural())
                    && self.open_fit(a, b, missing, opened, depth + 1);
            }
        }
        // A function of another signature (fewer parameters, a wider
        // result, as TypeScript allows): read by name, so adapted when read.
        if depth > 0 && self.fn_field_converts(from, target) {
            return true;
        }
        // A property's value of another type (`number` for `number |
        // string`): read by name, so converted when read.
        if depth > 0
            && from != Ty::AnyObject
            && from.dict_value().is_none()
            && from.members().iter().all(|m| !m.is_structural())
        {
            return self.can_coerce_to(from, target);
        }
        // (For a union: each member a member of it, or fitting its one
        // object type, `false | { borderWidth: number }` for `ViewStyle |
        // false | null`.)
        // (Or, for a union of object types, `{ translateX: AV } | { rotate:
        // AV }` for `{ translateX: number | AN } | { rotate: ... } | ...`,
        // the one of them it fits.)
        if from.is_union() && target.is_union() {
            let to = target.members();
            return from.members().into_iter().all(|m| {
                if to.contains(&m) || to.iter().any(|t| m.lit_within(*t)) {
                    return true;
                }
                if m.is_nullish() {
                    return false;
                }
                if target.is_nullable() {
                    return self.open_fit(m, target, missing, opened, depth + 1);
                }
                self.open_fit_one(m, &to, missing, opened, depth + 1)
            });
        }
        if from.is_structural() && !target.is_nullable() && target.is_union() {
            let to = target.members();
            if to.iter().all(|t| t.is_structural() && t.elem().is_none()) {
                return self.open_fit_one(from, &to, missing, opened, depth + 1);
            }
        }
        // `S | undefined` (an optional property) holding an `S`.
        if target.is_nullable() && !from.is_nullable() {
            let mut rest: Vec<Ty> = target
                .members()
                .into_iter()
                .filter(|m| !m.is_nullish())
                .collect();
            // (Of `StyleProp<TextStyle>`, `TextStyle | false |
            // RecursiveArray<…>`, the object type, for an object.)
            // (An `object`: the one object type it fits.)
            if rest.len() > 1 && (from == Ty::AnyObject || from.dict_value().is_some()) {
                return self.open_fit_one(from, &rest, missing, opened, depth + 1);
            }
            if rest.len() > 1 && from.is_structural() && from.elem().is_none() {
                rest.retain(|m| {
                    m.is_structural() && m.elem().is_none() && m.tuple_array().is_none()
                });
            }
            // (Of several object types, the one it fits: `{ label }` for
            // `{ type: "separator" } | { label?; … } | null`.)
            return match rest[..] {
                [t] => self.open_fit(from, t, missing, opened, depth + 1),
                [_, _, ..] if from.is_structural() && from.elem().is_none() => {
                    self.open_fit_one(from, &rest, missing, opened, depth + 1)
                }
                _ => false,
            };
        }
        // A union of such values: each member fits.
        if from.is_union() && !target.is_union() {
            return from
                .members()
                .into_iter()
                .all(|m| !m.is_nullish() && self.open_fit(m, target, missing, opened, depth + 1));
        }
        // An `object` for an object type whose properties are all optional
        // (`() => object` for `() => InputStyle`, as TypeScript allows): all
        // of them read by name.
        // (A dictionary too, `{ position: "absolute", ...style }` with
        // `style: Record<string, number>` for `ViewStyle`: as TypeScript,
        // which does not hold its values against optional properties, its
        // entries checked when read.)
        if from.dict_value().is_some() && target.is_structural() && target.elem().is_none() {
            let Some(want) = self.members_of(target) else {
                return false;
            };
            let fits = !want.fields.is_empty()
                && want.methods.iter().all(|m| {
                    m.0.starts_with("set#")
                        || (m.0.starts_with("get#")
                            && m.2.has_member(Ty::Undefined)
                            && self.castable(m.2))
                })
                && want
                    .fields
                    .clone()
                    .iter()
                    .all(|f| f.1.has_member(Ty::Undefined) && self.castable(f.1));
            if !fits {
                return false;
            }
            missing.extend(want.fields.iter().map(|f| f.0.clone()));
            if !opened.contains(&target) {
                opened.push(target);
            }
            return true;
        }
        if from == Ty::AnyObject && target.is_structural() && target.elem().is_none() {
            let Some(want) = self.members_of(target) else {
                return false;
            };
            // (Accessor names are a class's somewhere: `get#n` / `set#n`.)
            let optional = want
                .fields
                .iter()
                .all(|f| f.1.has_member(Ty::Undefined) && self.castable(f.1))
                && want.methods.iter().all(|m| {
                    m.0.starts_with("set#")
                        || (m.0.starts_with("get#")
                            && m.2.has_member(Ty::Undefined)
                            && self.castable(m.2))
                });
            if !optional || want.fields.is_empty() {
                return false;
            }
            missing.extend(want.fields.iter().map(|f| f.0.clone()));
            if !opened.contains(&target) {
                opened.push(target);
            }
            return true;
        }
        // (An interface value too: its object, whatever its class, read by
        // name where the target's itable is missing.)
        // (Or an object literal's class, one with accessors.)
        let anonymous = self
            .class_index(from)
            .is_some_and(|c| self.classes[c].anonymous);
        if !(from.is_structural() || anonymous) || !target.is_structural() {
            return false;
        }
        if self.structural_mismatch(from, target) == Some(None) {
            return true;
        }
        // (Recursive types, `content?: J[]` for `content?: DocNode[]`: fits
        // when the rest does.)
        if self.open_fit_assumed.contains(&(from, target)) {
            return true;
        }
        self.open_fit_assumed.push((from, target));
        let fits = self.open_fit_members(from, target, anonymous, missing, opened, depth);
        self.open_fit_assumed.pop();
        fits
    }

    /// Whether `from` fits exactly one of the object types `to` (see
    /// `open_fit`).
    fn open_fit_one(
        &mut self,
        from: Ty,
        to: &[Ty],
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let mut found = None;
        for &t in to
            .iter()
            .filter(|t| t.is_structural() && t.elem().is_none())
        {
            let (mut mi, mut op) = (missing.clone(), opened.clone());
            if self.open_fit(from, t, &mut mi, &mut op, depth) {
                if found.is_some() {
                    return false;
                }
                found = Some((mi, op));
            }
        }
        match found {
            Some((mi, op)) => {
                *missing = mi;
                *opened = op;
                true
            }
            None => false,
        }
    }

    /// [`Self::open_fit`] of object types `from` and `target`, by their
    /// members.
    fn open_fit_members(
        &mut self,
        from: Ty,
        target: Ty,
        anonymous: bool,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let have = match self.members_of(from) {
            Some(m) => Some(m),
            None if anonymous => self.class_members(from).map(std::rc::Rc::new),
            None => None,
        };
        let (Some(have), Some(want)) = (have, self.members_of(target)) else {
            return false;
        };
        if want.ctor.is_some() || !want.generic.is_empty() {
            return false;
        }
        let mut lacks = Vec::new();
        for (n, u, _) in &want.fields {
            let g = crate::accessor::getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == *n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2))
                // (An object literal's getter: the function in its hidden
                // field `get#n#fn`.)
                .or_else(|| {
                    let lit = format!("{g}#fn");
                    have.fields
                        .iter()
                        .find(|f| f.0 == lit)
                        .and_then(|f| f.1.signature())
                        .filter(|(ps, _)| ps.is_empty())
                        .map(|(_, r)| r)
                });
            match have_ty {
                Some(t) => {
                    if !self.open_fit(t, *u, missing, opened, depth + 1) {
                        return false;
                    }
                }
                // (`unknown` / `any` hold `undefined` too: `dragValue?:
                // unknown`.)
                None if u.has_member(Ty::Undefined) || matches!(*u, Ty::Unknown | Ty::Any) => {
                    lacks.push(n.clone())
                }
                None => return false,
            }
        }
        for (n, params, ret) in &want.methods {
            if have
                .methods
                .iter()
                .any(|m| m.0 == *n && m.1 == *params && m.2 == *ret)
            {
                continue;
            }
            let Some(prop) = n.strip_prefix("get#").or_else(|| n.strip_prefix("set#")) else {
                return false;
            };
            let getter = n.starts_with("get#");
            let want_ty = if getter {
                *ret
            } else {
                match params.first() {
                    Some(&p) => p,
                    None => return false,
                }
            };
            // A property `from` has (as a field or an accessor): its value
            // fits (written values are checked when written).
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == prop)
                .map(|f| f.1)
                .or_else(|| {
                    let g = crate::accessor::getter(prop);
                    have.methods.iter().find(|m| m.0 == g).map(|m| m.2)
                });
            if let Some(t) = have_ty {
                if getter && !self.open_fit(t, want_ty, missing, opened, depth + 1) {
                    return false;
                }
                continue;
            }
            if !want_ty.has_member(Ty::Undefined) {
                return false;
            }
            if !lacks.iter().any(|l| l == prop) {
                lacks.push(prop.to_string());
            }
        }
        // (Without an itable for `target`, all of its properties are read
        // by name: values of types that can be checked, or functions that
        // `from` holds in fields of fitting types or lacks; see
        // `hir::Iface::field_classes`.)
        // (A property of an object type is a field of its objects' class;
        // a class's own accessor, or an object literal's getter, is not.)
        let from_class = self
            .class_index(from)
            .filter(|&c| !self.classes[c].anonymous);
        let fn_ok = |c: &Self, n: &str, u: Ty| {
            let g = crate::accessor::getter(n);
            let accessor = from_class.is_some_and(|k| c.has_accessor(k, n))
                || have.fields.iter().any(|f| f.0 == format!("{g}#fn"));
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            crate::iface::fn_like(u) && !accessor && have_ty.is_none_or(|t| c.fn_field_fits(t, u))
        };
        // (A function of another signature, `fn_field_converts`: its class
        // is not among those holding the property's type, so it is read by
        // name and adapted, `hir::Iface::field_adapters`.)
        let fn_converts = |c: &mut Self, n: &str, u: Ty| {
            let g = crate::accessor::getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            have_ty.is_some_and(|t| c.fn_field_converts(t, u))
        };
        // (A property `from` lacks reads as `undefined` whatever its type:
        // a value of a type that cannot be checked found there at run time
        // is an error. One that is a function or another value, `boolean |
        // (() => boolean)`, is adapted whatever `from` holds.)
        let lacked = |n: &str| lacks.iter().any(|l| l == n);
        let readable = want.fields.iter().all(|f| {
            self.castable(f.1)
                || fn_ok(self, &f.0, f.1)
                || lacked(&f.0)
                || self.value_or_fn(f.1)
                || fn_converts(self, &f.0, f.1)
        }) && want.methods.iter().all(|m| match m.0.strip_prefix("get#") {
            Some(p) => {
                self.castable(m.2)
                    || fn_ok(self, p, m.2)
                    || lacked(p)
                    || self.value_or_fn(m.2)
                    || fn_converts(self, p, m.2)
            }
            None => true,
        });
        if !readable {
            return false;
        }
        missing.extend(lacks);
        if !opened.contains(&target) {
            opened.push(target);
        }
        true
    }

    /// Whether `from as target` reads `target` by name: `from` a union of
    /// object types (no `null` / `undefined`), some member converting to
    /// the object type `target`, whose properties can be checked when read.
    fn union_open(&mut self, from: Ty, target: Ty) -> bool {
        if !from.is_union() || from.is_nullable() || !target.is_structural() {
            return false;
        }
        let members = from.members();
        if !members
            .iter()
            .all(|m| m.is_structural() || self.class_index(*m).is_some())
        {
            return false;
        }
        let Some(want) = self.members_of(target) else {
            return false;
        };
        let readable = want.fields.iter().all(|f| self.castable(f.1))
            && want.methods.iter().all(|m| {
                m.0.starts_with("set#") || (m.0.starts_with("get#") && self.castable(m.2))
            });
        readable && members.iter().any(|m| self.can_coerce_to(*m, target))
    }

    fn open_conversion(&mut self, from: Ty, target: Ty) -> Option<Vec<String>> {
        // An object type whose properties the target has (`{} as T`): the
        // target's other properties, required ones included.
        if matches!(from.kind_ref(), tsl_hir::TyKind::Object(_)) && target.is_structural() {
            let have = self.members_of(from)?;
            let want = self.members_of(target)?;
            let fits = have.fields.iter().all(|(n, t, _)| {
                want.fields
                    .iter()
                    .any(|(m, u, _)| m == n && (u == t || self.same_repr_subtype(*u, *t)))
            });
            if !fits {
                return None;
            }
            let missing: Vec<String> = want
                .fields
                .iter()
                .filter(|(n, _, _)| !have.fields.iter().any(|f| f.0 == *n))
                .map(|f| f.0.clone())
                .chain(
                    want.methods
                        .iter()
                        .map(|m| m.0.strip_prefix("get#").unwrap_or(&m.0).to_string()),
                )
                .collect();
            return (!missing.is_empty()).then_some(missing);
        }
        // A dictionary as an object type of properties of its values' type
        // (`Object.fromEntries(..) as Record<Id, string>`): every property
        // is read by name, from the dictionary.
        if let Some(v) = from.dict_value() {
            if !target.is_structural() {
                return None;
            }
            let want = self.members_of(target)?;
            if !want.methods.is_empty() || want.fields.is_empty() {
                return None;
            }
            let fits = want.fields.iter().all(|(_, u, _)| {
                *u == v || self.same_repr_subtype(v, *u) || self.can_coerce_to(v, *u)
            });
            return fits.then(|| want.fields.iter().map(|f| f.0.clone()).collect());
        }
        let class = self.class_index(from)?;
        if !target.is_structural() || self.classes[class].is_abstract {
            return None;
        }
        let mut rest = (*self.members_of(target)?).clone();
        let mut missing = Vec::new();
        let declares = |c: &Self, n: &str| {
            c.classes[class].field(n).is_some()
                || c.classes[class].method(n).is_some()
                || c.classes[class]
                    .method(&crate::accessor::getter(n))
                    .is_some()
        };
        rest.fields.retain(|(n, t, _)| {
            let optional = t.has_member(Ty::Undefined) || matches!(*t, Ty::Unknown | Ty::Any);
            if declares(self, n) || !optional {
                return true;
            }
            missing.push(n.clone());
            false
        });
        rest.methods.retain(|(n, _, r)| {
            let Some(prop) = n.strip_prefix("get#").or_else(|| n.strip_prefix("set#")) else {
                return true;
            };
            if declares(self, prop) || !r.has_member(Ty::Undefined) {
                return true;
            }
            if n.starts_with("get#") && r.non_null().signature().is_none() {
                missing.push(prop.to_string());
                return false;
            }
            true
        });
        if missing.is_empty() || self.class_mismatch(class, &rest).is_some() {
            return None;
        }
        Some(missing)
    }

    /// Whether a value of type `src` may also be a `target` (a checked
    /// `as` can succeed): a union with such a member, a class and one of
    /// its subclasses, or an interface or object type and a class or
    /// another such type.
    fn may_overlap(&self, src: Ty, target: Ty) -> bool {
        if src.is_union() {
            return src
                .members()
                .iter()
                .any(|m| *m == target || self.may_overlap(*m, target));
        }
        match (self.class_index(src), self.class_index(target)) {
            (Some(a), Some(b)) => self.is_subclass(b, a),
            (_, b) if src.is_structural() => b.is_some() || target.is_structural(),
            _ => false,
        }
    }

    /// Whether a function value of type `have` (a field's type) is, as it
    /// is, a value of function type `want` (read by name without a check).
    pub(crate) fn fn_field_fits(&self, have: Ty, want: Ty) -> bool {
        have == want || have == want.non_null() || self.same_repr_subtype(have, want)
    }

    /// Whether an `any` value can be checked and converted to `t`.
    pub(crate) fn castable(&self, t: Ty) -> bool {
        self.castable_in(t, &mut Vec::new())
    }

    /// [`Self::castable`]; `seen` the array types being checked (a
    /// recursive type, `type R = (T | R)[]`, is castable when the rest of
    /// it is: its elements checked against it).
    fn castable_in(&self, t: Ty, seen: &mut Vec<Ty>) -> bool {
        let simple = |t: Ty| {
            t.is_numeric()
                || t == Ty::Bool
                || t == Ty::Str
                || self.class_index(t).is_some()
                || t.is_structural()
        };
        if t.is_nullish() || simple(t) || t.is_literal() {
            return true;
        }
        if let Some(e) = t.elem() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            let ok = e.is_dynamic() || self.castable_in(e, seen);
            seen.pop();
            return ok;
        }
        if let Some(v) = t.dict_value() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            let ok = v.is_dynamic() || self.castable_in(v, seen);
            seen.pop();
            return ok;
        }
        // (A union of such types; see `cast_target_of` in `tsl-mir`.)
        // (Of the members of a recursive alias among its members, `Item |
        // null` in `Item`'s definition.)
        let t = t.flat();
        t.is_union()
            && !t.is_dynamic()
            && t.members()
                .into_iter()
                .all(|m| !m.is_union() && self.castable_in(m, seen))
    }

    /// A binary operator with an `any` operand (design doc 1.2.2, P2).
    /// `l == r` (`l != r` when `!equal`) on values that may both be `null`
    /// or `undefined`: `(#a == null) ? (#b == null) : #a === #b`.
    fn loose_eq(
        &mut self,
        ctx: &mut FnCtx,
        l: hir::Expr,
        r: hir::Expr,
        equal: bool,
        span: Span,
    ) -> hir::Expr {
        let mut stmts = Vec::new();
        let a = self.temp(ctx, l, &mut stmts);
        let b = self.temp(ctx, r, &mut stmts);
        let a_nullish = self.null_compare(a.clone(), hir::TypeTest::Nullish, true, span);
        let b_nullish = self.null_compare(b.clone(), hir::TypeTest::Nullish, equal, span);
        let (a, b) = (self.coerce(a, Ty::Unknown), self.coerce(b, Ty::Unknown));
        let strict = mk(
            ExprKind::ValueEq {
                lhs: Box::new(a),
                rhs: Box::new(b),
                equal,
            },
            Ty::Bool,
            span,
        );
        let value = mk(
            ExprKind::Cond {
                cond: Box::new(a_nullish),
                then: Box::new(b_nullish),
                else_: Box::new(strict),
            },
            Ty::Bool,
            span,
        );
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            Ty::Bool,
            span,
        )
    }

    fn dynamic_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        // `===` / `!==` compare `unknown` values by identity / value, as in
        // TypeScript.
        if (l.ty.is_dynamic() || r.ty.is_dynamic())
            && matches!(op, ast::BinaryOp::Eq | ast::BinaryOp::Ne)
        {
            let l = self.coerce(l, Ty::Unknown);
            let r = self.coerce(r, Ty::Unknown);
            return mk(
                ExprKind::ValueEq {
                    lhs: Box::new(l),
                    rhs: Box::new(r),
                    equal: op == ast::BinaryOp::Eq,
                },
                Ty::Bool,
                span,
            );
        }
        if l.ty == Ty::Any || r.ty == Ty::Any {
            return self.any_binary(op, l, r, span);
        }
        if l.ty.is_dynamic() || r.ty.is_dynamic() {
            let u = if l.ty.is_dynamic() { &l } else { &r };
            self.diags.push(
                Diagnostic::error(
                    codes::BAD_OPERANDS,
                    format!("operator `{}` cannot be applied to `unknown`", op.as_str()),
                )
                .with_span(u.span)
                .with_help("narrow the value first, e.g. with `typeof`"),
            );
            return error_expr(span);
        }
        unreachable!("dynamic_binary without an `unknown` operand")
    }

    /// A binary operator with an `any` operand (design doc 11.17, P2006):
    /// `+` by the operands' kinds at run time, comparisons as JavaScript
    /// orders values, other arithmetic on the operands as numbers.
    fn any_binary(
        &mut self,
        op: ast::BinaryOp,
        l: hir::Expr,
        r: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        use ast::BinaryOp as B;

        use crate::prelude::PreludeFn;
        self.perf(
            codes::PERF_ANY_OP,
            format!("operator `{}` on an `any` value at run time", op.as_str()),
            span,
            "give the value a type",
        );
        let any = |c: &mut Self, x: hir::Expr| c.coerce(x, Ty::Unknown);
        match op {
            B::Add => {
                let (l, r) = (any(self, l), any(self, r));
                let v = self.call_prelude_fn_hir(PreludeFn::AnyAdd, &[], vec![l, r], span);
                let mut v = v;
                v.ty = Ty::Any;
                v
            }
            B::Lt | B::Gt | B::Le | B::Ge => {
                let (l, r) = (any(self, l), any(self, r));
                let c = self.call_prelude_fn_hir(PreludeFn::AnyCompare, &[], vec![l, r], span);
                let zero = mk(ExprKind::Const(Const::F64(0.0)), Ty::F64, span);
                self.numeric_binary_hir(op, c, zero, span)
            }
            _ => {
                let num = |c: &mut Self, x: hir::Expr| {
                    if x.ty.is_dynamic() {
                        c.call_prelude_fn_hir(PreludeFn::ToNumber, &[], vec![x], span)
                    } else {
                        x
                    }
                };
                let (l, r) = (num(self, l), num(self, r));
                self.numeric_binary_hir(op, l, r, span)
            }
        }
    }

    pub(crate) fn bad_operands(&mut self, op: ast::BinaryOp, a: Ty, b: Ty, span: Span) {
        let mut d = Diagnostic::error(
            codes::BAD_OPERANDS,
            format!(
                "operator `{}` cannot be applied to `{a}` and `{b}`",
                op.as_str()
            ),
        )
        .with_span(span);
        if a.is_numeric() && b.is_numeric() {
            d = d.with_help(
                "the operands have different numeric types; convert one explicitly, e.g. with \
                 `f64(...)` or `i32(...)`",
            );
        }
        self.diags.push(d);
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
        Some(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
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
                    return mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(res),
                        },
                        elem_ty,
                        span,
                    );
                }
            }
        }
        if self.dict_entry_target(ctx, target) {
            // `x++` on a `let x!: T` variable (`T | undefined` until
            // assigned): `x = x! + 1`; on a dictionary entry `d[k]`: `d[k]
            // = d[k] + 1` (a `TypeError` when missing).
            let mut stmts = Vec::new();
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
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(res),
                },
                ty,
                span,
            );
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
        if !ty.is_numeric() && ty != Ty::Error {
            self.error(
                codes::BAD_OPERANDS,
                format!("`++`/`--` needs a numeric variable, found `{ty}`"),
                target.span,
            );
            return error_expr(span);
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
        op: Option<ast::BinaryOp>,
        target: &ast::Expr,
        value: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        if let Some(t) = self.ns_rewrite(ctx, target) {
            return self.assign(ctx, op, &t, value, span);
        }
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
                    return mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(res),
                        },
                        elem_ty,
                        span,
                    );
                }
            }
        }
        if let Some(bop) = op.filter(|_| self.dict_entry_target(ctx, target)) {
            // `x op= v` on a `let x!: T` variable (`T | undefined` until
            // assigned): `x = x! op v`.
            let next = e(
                ast::ExprKind::Binary {
                    op: bop,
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
                if let Some(v) = self.path_of(ctx, object).and_then(|(_, t)| t.dict_value()) {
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
                if self.path_of(ctx, object).is_some_and(|(_, t)| t == Ty::Any) {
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
                    return mk(
                        ExprKind::Seq {
                            stmts,
                            value: Box::new(result),
                        },
                        ty,
                        span,
                    );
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

    /// Whether `target` is an entry of a dictionary named by a path,
    /// `d.k` or `d[k]` with `k` a name or a literal (evaluated again
    /// without effects: `d[k] += v` is `d[k] = d[k] + v`).
    fn dict_entry_target(&mut self, ctx: &mut FnCtx, target: &ast::Expr) -> bool {
        let object = match &target.kind {
            ast::ExprKind::Member {
                object,
                optional: false,
                ..
            } => object,
            ast::ExprKind::Index {
                object,
                index,
                optional: false,
            } if matches!(
                index.kind,
                ast::ExprKind::Ident(_) | ast::ExprKind::Str(_) | ast::ExprKind::Number { .. }
            ) =>
            {
                object
            }
            _ => return false,
        };
        self.path_of(ctx, object)
            .is_some_and(|(_, t)| t.dict_value().is_some())
    }

    /// Checks an index: an integer (converted to `i32`) or a `number`.
    fn check_index(&mut self, ctx: &mut FnCtx, index: &ast::Expr) -> hir::Expr {
        let mut idx = self.check_expr(ctx, index, Some(Ty::I32));
        // (A numeric literal type, `0 | 1`: as its base.)
        if idx.ty.is_literal() && idx.ty.repr().is_numeric() {
            idx.ty = idx.ty.repr();
        }
        match idx.ty {
            Ty::F64 | Ty::Error | Ty::I32 => idx,
            Ty::U8 => self.coerce(idx, Ty::I32),
            t => {
                self.diags.push(
                    Diagnostic::error(
                        codes::TYPE_MISMATCH,
                        format!("an index must be an `i32` or a `number`, found `{t}`"),
                    )
                    .with_span(index.span)
                    .with_help("convert it with `i32(...)`"),
                );
                error_expr(index.span)
            }
        }
    }

    /// A tuple read as an array (to iterate or spread it): a new array of
    /// its elements, of their common type. Other values are returned as
    /// they are.
    /// The element type of a union of array types (`readonly A[] | B[]`):
    /// `A | B`.
    pub(crate) fn union_array_elem(ty: Ty) -> Option<Ty> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let elems: Option<Vec<Ty>> = members.iter().map(|m| m.elem()).collect();
        Some(Ty::union(elems?))
    }

    /// A union of array types whose elements have one representation as
    /// one read-only array of the union of their element types (for
    /// iterating and spreading it, as in TypeScript).
    pub(crate) fn union_arrays_as_array(&mut self, value: hir::Expr) -> hir::Expr {
        let Some(u) = Self::union_array_elem(value.ty) else {
            return value;
        };
        let elems: Vec<Ty> = value.ty.members().iter().filter_map(|m| m.elem()).collect();
        if !elems.iter().all(|&e| self.elem_repr_within(e, u)) {
            return value;
        }
        let mut value = value;
        value.ty = Ty::readonly_array(u);
        value
    }

    /// Whether array elements of type `e` can be read as elements of type
    /// `u` (a union containing it) as they are: the same values (in a union,
    /// references as they are, numbers and booleans boxed).
    pub(crate) fn elem_repr_within(&self, e: Ty, u: Ty) -> bool {
        if e == u {
            return true;
        }
        let um = u.members();
        if um.len() < 2 {
            return self.same_repr_subtype(e, u);
        }
        let em = e.members();
        let boxed = em.len() >= 2;
        em.iter().all(|&m| {
            (m.is_reference() || boxed)
                && um
                    .iter()
                    .any(|&t| t == m || m.lit_within(t) || self.upcasts_to(m, t))
        })
    }

    pub(crate) fn tuple_as_array(&mut self, ctx: &mut FnCtx, value: hir::Expr) -> hir::Expr {
        let (Some(elems), Some(elem)) = (
            crate::typeops::tuple_elems(value.ty),
            crate::typeops::tuple_union(value.ty),
        ) else {
            return value;
        };
        let span = value.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, value, &mut stmts);
        let items = (0..elems.len())
            .map(|i| {
                e(
                    ast::ExprKind::Index {
                        object: Box::new(tmp.clone()),
                        index: Box::new(e(
                            ast::ExprKind::Number {
                                value: i as f64,
                                is_int: true,
                            },
                            span,
                        )),
                        optional: false,
                    },
                    span,
                )
            })
            .collect();
        let array = self.check_expr(
            ctx,
            &e(ast::ExprKind::Array(items), span),
            Some(Ty::array(elem)),
        );
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(array),
            },
            Ty::array(elem),
            span,
        )
    }

    /// Checks `expr as const`: array literals infer exact tuple types (and
    /// nested object/array literals propagate `as const` recursively) unless an
    /// explicit non-empty array type is expected.
    fn check_const_assert(
        &mut self,
        ctx: &mut FnCtx,
        inner: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expects_array = expected.is_some_and(|t| {
            let n = t.non_null();
            n.elem().is_some() && n != Ty::array(Ty::Never)
        });
        match &inner.kind {
            ast::ExprKind::Array(items)
                if !expects_array
                    && !items
                        .iter()
                        .any(|x| matches!(x.kind, ast::ExprKind::Spread(_))) =>
            {
                if items.is_empty() {
                    return mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Never), span);
                }
                let props: Vec<(ast::Ident, ast::Expr)> = items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let wrapped = ast::Expr {
                            kind: ast::ExprKind::ConstAssert(Box::new(x.clone())),
                            span: x.span,
                        };
                        (
                            ast::Ident {
                                name: i.to_string(),
                                span: x.span,
                            },
                            wrapped,
                        )
                    })
                    .collect();
                self.object_literal(ctx, &props, expected, span)
            }
            ast::ExprKind::Object(props) => {
                // (Spread values as they are: their properties keep their
                // types, `{ ...frame(), width: 88 } as const`.)
                let wrapped: Vec<(ast::Ident, ast::Expr)> = props
                    .iter()
                    .map(|(k, v)| {
                        if k.name == "..." {
                            return (k.clone(), v.clone());
                        }
                        (
                            k.clone(),
                            ast::Expr {
                                kind: ast::ExprKind::ConstAssert(Box::new(v.clone())),
                                span: v.span,
                            },
                        )
                    })
                    .collect();
                if props.iter().any(|(k, _)| k.name == "...") {
                    let object = ast::Expr {
                        kind: ast::ExprKind::Object(wrapped),
                        span,
                    };
                    return self.check_expr(ctx, &object, expected);
                }
                self.object_literal(ctx, &wrapped, expected, span)
            }
            // (A scalar keeps its literal type, as in TypeScript.)
            _ => {
                self.keep_literals = true;
                self.check_expr(ctx, inner, expected)
            }
        }
    }

    /// `[a, ...t]` with tuples spread where a tuple is expected (`[...bezier]`
    /// for `Bezier`): the tuple of their elements.
    fn tuple_spread_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        // Tuples spread where a tuple is expected (`[...bezier]`
        // for `Bezier`): their elements, so the result is a tuple.
        let tuple_expected = expected.is_some_and(|t| {
            t.members()
                .into_iter()
                .any(|m| crate::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty()))
        });
        let spreads_tuples = tuple_expected
            && items
                .iter()
                .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
            && items.iter().all(|x| match &x.kind {
                ast::ExprKind::Spread(inner) => {
                    let (t, _) = self.speculate(|c| c.check_expr(ctx, inner, None).ty);
                    crate::typeops::tuple_elems(t).is_some()
                }
                _ => true,
            });
        if spreads_tuples {
            let mut stmts = Vec::new();
            let mut expanded = Vec::new();
            let mut ok = true;
            for item in items {
                let ast::ExprKind::Spread(inner) = &item.kind else {
                    expanded.push(item.clone());
                    continue;
                };
                let v = self.check_expr(ctx, inner, None);
                let Some(n) = crate::typeops::tuple_elems(v.ty).map(|es| es.len()) else {
                    ok = false;
                    break;
                };
                let tmp = self.bind_temp(ctx, v, &mut stmts);
                for k in 0..n {
                    expanded.push(ast::Expr {
                        kind: ast::ExprKind::Index {
                            object: Box::new(tmp.clone()),
                            index: Box::new(ast::Expr {
                                kind: ast::ExprKind::Number {
                                    value: k as f64,
                                    is_int: true,
                                },
                                span: item.span,
                            }),
                            optional: false,
                        },
                        span: item.span,
                    });
                }
            }
            if ok || !stmts.is_empty() {
                let value = self.check_tuple_literal(ctx, &expanded, expected, span);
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
            // (Checked again as written.)
            let _ = stmts;
        }
        None
    }

    fn array_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expected = expected.map(one_array_of);
        if expected == Some(Ty::Error) {
            // The annotation was already reported.
            for item in items {
                self.check_expr(ctx, item, None);
            }
            return error_expr(span);
        }
        let expected_elem = expected.and_then(|t| t.elem());
        if items.is_empty() {
            return match expected_elem {
                Some(e) => mk(ExprKind::ArrayLit(Vec::new()), Ty::array(e), span),
                // Where any value goes (`expect(xs).toEqual([])`; `never[]`
                // in TypeScript): an `unknown[]` (read back as `unknown[]`).
                None if matches!(expected, Some(Ty::Unknown | Ty::Any)) => {
                    mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Unknown), span)
                }
                None => {
                    self.diags.push(
                        Diagnostic::error(
                            codes::CANNOT_INFER,
                            "cannot infer the element type of an empty array",
                        )
                        .with_span(span)
                        .with_help(
                            "add a type annotation (`let a: number[] = [];`), or put values into the array later in the same block (`a.push(x)`)",
                        ),
                    );
                    error_expr(span)
                }
            };
        }
        let mut out: Vec<hir::Expr> = Vec::new();
        match expected_elem {
            Some(e) => {
                for item in items {
                    out.push(self.check_expr_coerce(ctx, item, e));
                }
            }
            None => {
                // Infer: check each item with the type found so far as a
                // hint, then convert everything to the common type (as in
                // TypeScript, `[1, "a"]` is a `(number | string)[]`).
                let mut ty: Option<Ty> = None;
                // (Inside an `unknown` value, `[]` is an `unknown[]`.)
                let open = expected.filter(|t| matches!(*t, Ty::Unknown | Ty::Any));
                for item in items {
                    let hint = ty.filter(|t| t.is_numeric()).or(open.filter(|_| {
                        matches!(
                            item.kind,
                            ast::ExprKind::Array(_) | ast::ExprKind::Object(_)
                        )
                    }));
                    let x = self.check_expr(ctx, item, hint);
                    ty = Some(match ty {
                        None => x.ty,
                        Some(t) => crate::typeops::common_type(t, x.ty),
                    });
                    out.push(x);
                }
                let t = self.reduce_subtypes(ty.expect("non-empty"));
                if t == Ty::Error {
                    return error_expr(span);
                }
                // Object literals with different properties (`[{ id: "a" },
                // { id: "b", locked: true }]`): of one object type, those
                // missing in some `T | undefined`, as TypeScript normalizes
                // them (checked again with it).
                if let Some(n) = self.normalized_array_items(items, &out) {
                    out = items
                        .iter()
                        .map(|item| self.check_expr_coerce(ctx, item, n))
                        .collect();
                    let elem = Ty::array(n);
                    return mk(ExprKind::ArrayLit(out), elem, span);
                }
                if !t.is_value() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("arrays cannot hold `{t}` values"),
                        span,
                    );
                    return error_expr(span);
                }
                out = out.into_iter().map(|x| self.coerce(x, t)).collect();
            }
        }
        let elem = out.first().map(|x| x.ty).unwrap_or(Ty::Error);
        let elem = expected_elem.unwrap_or(elem);
        if elem == Ty::Error {
            return error_expr(span);
        }
        mk(ExprKind::ArrayLit(out), Ty::array(elem), span)
    }

    /// The normalized type of array items that are object literals of
    /// simple values with different properties (see `array_literal`).
    fn normalized_array_items(&self, items: &[ast::Expr], checked: &[hir::Expr]) -> Option<Ty> {
        if items.len() < 2 {
            return None;
        }
        // (Getters, `get count() { ... }`, are properties of their result
        // types.)
        let simple = |e: &ast::Expr| match &e.kind {
            ast::ExprKind::Object(props) => props.iter().all(|(k, v)| {
                k.name.starts_with("get#")
                    || (k.name != "..."
                        && !k.name.starts_with("set#")
                        && crate::defaults::simple_operand(v))
            }),
            _ => false,
        };
        if !items.iter().all(simple) {
            return None;
        }
        // (A literal with getters is of a class of its own: its fields.)
        let fields_of = |t: Ty| match t.kind() {
            tsl_hir::TyKind::Object(fields) => Some(fields),
            _ => self.class_index(t).map(|c| {
                self.classes[c]
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty))
                    .collect()
            }),
        };
        let getters_as_fields = |t: Ty| match fields_of(t) {
            Some(fields) => Ty::object(
                fields
                    .into_iter()
                    .map(|(n, ft)| {
                        match (
                            n.strip_prefix("get#").and_then(|p| p.strip_suffix("#fn")),
                            ft.signature(),
                        ) {
                            // (Taking `this` or nothing.)
                            (Some(p), Some((ps, r))) if ps.len() <= 1 => (p.to_string(), r),
                            _ => (n, ft),
                        }
                    })
                    .collect(),
            ),
            _ => t,
        };
        let getters = checked.iter().any(|x| getters_as_fields(x.ty) != x.ty);
        let checked: Vec<Ty> = checked.iter().map(|x| getters_as_fields(x.ty)).collect();
        let names = |t: Ty| {
            let mut v: Vec<String> = match t.kind() {
                tsl_hir::TyKind::Object(f) => f.into_iter().map(|x| x.0).collect(),
                _ => Vec::new(),
            };
            v.sort();
            v
        };
        let first = *checked.first()?;
        if !getters && checked.iter().all(|&x| names(x) == names(first)) {
            return None;
        }
        let mut acc = first;
        for &x in &checked[1..] {
            if x != acc {
                acc = crate::typeops::normalized_objects_with(acc, x, true)?;
            }
        }
        Some(acc)
    }

    /// Union `t` without the members that are references to subclasses of
    /// other members (as in TypeScript, `[buf, new Uint8Array()]` is a
    /// `Uint8Array[]` when `Buffer` extends `Uint8Array`).
    pub(crate) fn reduce_subtypes(&self, t: Ty) -> Ty {
        if !t.is_union() {
            return t;
        }
        let members = t.members();
        let kept: Vec<Ty> = members
            .iter()
            .copied()
            .filter(|&m| {
                !(m.is_reference()
                    && !m.is_nullish()
                    && members.iter().any(|&o| o != m && self.upcasts_to(m, o)))
            })
            .collect();
        if kept.len() == members.len() {
            t
        } else {
            Ty::union(kept)
        }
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// `obj.method(args)` for a checked receiver.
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
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// `object.pop()` under `!`: on an array, the last element without
    /// boxing (an empty array is a `TypeError`, as `!` on `undefined`);
    /// otherwise the ordinary method call, as `Err`. `None` when `e` is not
    /// such a call (nothing is checked then).
    fn pop_non_null(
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
                mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(call)],
                        value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)),
                    },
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
        Ok(mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Let { local, init: obj }],
                value: Box::new(result),
            },
            Ty::Any,
            span,
        ))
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
        let obj = str_literal_as_string(obj);
        // A method of `never` (unreachable code): its arguments are checked,
        // the result is `never`.
        if obj.ty == Ty::Never {
            let stmts = args
                .iter()
                .map(|a| hir::Stmt::Expr(self.check_expr(ctx, a, None)))
                .collect();
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(obj),
                },
                Ty::Never,
                span,
            );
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
                        return mk(
                            ExprKind::Seq {
                                stmts,
                                value: Box::new(value),
                            },
                            ty,
                            span,
                        );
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
        for a in args {
            self.check_expr(ctx, a, None);
        }
        error_expr(span)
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
            return Ok(mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(mk(ExprKind::Const(Const::Undefined), Ty::Void, span)),
                },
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
        Ok(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(acc),
            },
            ty,
            span,
        ))
    }

    /// A call with spread arguments: `Math.max(...xs)` / `Math.min(...xs)`
    /// fold the array; a tuple spread is passed as its elements (as in
    /// TypeScript, `f(...t)` with `t: [A, B]` is `f(t[0], t[1])`). Spread
    /// operands are evaluated first, into hidden variables.
    fn call_spread(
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
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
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
                for a in args {
                    self.check_expr(ctx, a, None);
                }
                return error_expr(span);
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
}

/// The value of `e` when it is a constant string (possibly after side
/// effects: `typeof x` of a static type is `Seq { x; "tag" }`).
fn const_str(e: &hir::Expr) -> Option<&str> {
    match &e.kind {
        ExprKind::Const(hir::Const::Str(s)) => Some(s),
        ExprKind::Seq { value, .. } => const_str(value),
        _ => None,
    }
}

/// The statements that evaluate `e` for its side effects only (none for
/// constants and variable reads).
fn side_effects(e: hir::Expr) -> Vec<hir::Stmt> {
    match e.kind {
        ExprKind::Const(_) | ExprKind::Load(hir::Place::Local(_)) => Vec::new(),
        ExprKind::Seq { mut stmts, value } => {
            stmts.extend(side_effects(*value));
            stmts
        }
        _ => vec![hir::Stmt::Expr(e)],
    }
}

/// `stmts` then the constant `value`.
fn seq_const(stmts: Vec<hir::Stmt>, value: hir::Const, ty: Ty, span: Span) -> hir::Expr {
    let c = mk(ExprKind::Const(value), ty, span);
    if stmts.is_empty() {
        return c;
    }
    mk(
        ExprKind::Seq {
            stmts,
            value: Box::new(c),
        },
        ty,
        span,
    )
}

/// The boolean constant `e` evaluates to (after side effects), if any.
fn const_bool(e: &hir::Expr) -> Option<bool> {
    match &e.kind {
        ExprKind::Const(hir::Const::Bool(b)) => Some(*b),
        ExprKind::Seq { value, .. } => const_bool(value),
        _ => None,
    }
}

/// `lhs && rhs` / `lhs || rhs` on booleans; decided now when `lhs` is a
/// constant (`true && x` is `x`, `false && x` is `false`).
fn logical_bool(and: bool, lhs: hir::Expr, rhs: hir::Expr, span: Span) -> hir::Expr {
    match const_bool(&lhs) {
        Some(b) if b == and => {
            let stmts = side_effects(lhs);
            if stmts.is_empty() {
                rhs
            } else {
                let ty = rhs.ty;
                mk(
                    ExprKind::Seq {
                        stmts,
                        value: Box::new(rhs),
                    },
                    ty,
                    span,
                )
            }
        }
        Some(b) => seq_const(side_effects(lhs), hir::Const::Bool(b), Ty::Bool, span),
        None => mk(
            ExprKind::Logical {
                and,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            Ty::Bool,
            span,
        ),
    }
}

/// The HIR operator of an arithmetic or bitwise AST operator.
fn bin_op(op: ast::BinaryOp) -> BinOp {
    match op {
        ast::BinaryOp::Add => BinOp::Add,
        ast::BinaryOp::Sub => BinOp::Sub,
        ast::BinaryOp::Mul => BinOp::Mul,
        ast::BinaryOp::Div => BinOp::Div,
        ast::BinaryOp::Rem => BinOp::Rem,
        ast::BinaryOp::Exp => BinOp::Pow,
        ast::BinaryOp::Shl => BinOp::Shl,
        ast::BinaryOp::Shr => BinOp::Shr,
        ast::BinaryOp::UShr => BinOp::UShr,
        ast::BinaryOp::BitAnd => BinOp::BitAnd,
        ast::BinaryOp::BitOr => BinOp::BitOr,
        ast::BinaryOp::BitXor => BinOp::BitXor,
        _ => unreachable!("not an arithmetic operator: {op:?}"),
    }
}

impl Checker<'_> {
    /// Whether `from` is a subclass type of class type `to`.
    pub(crate) fn upcasts_to(&self, from: Ty, to: Ty) -> bool {
        if Self::match_array_upcast(from, to) {
            return true;
        }
        // An array as a `readonly` array of the same elements, or of
        // supertypes with the same representation (only reading makes
        // this covariance sound).
        if let hir::TyKind::ReadonlyArray(te) = to.kind() {
            if let Some(fe) = from.elem() {
                return from != to && self.same_repr_subtype(fe, te);
            }
        }
        // An array as an array of supertypes (as in TypeScript): writes
        // through it are checked against the array's own element type
        // (`tsl_mir::Inst::ArrayStoreCheck`).
        if let hir::TyKind::Array(te) = to.kind() {
            if let Some(fe) = from.elem() {
                // (`any[]` as `unknown[]` and back: the same values.)
                return from != to
                    && fe != te
                    && ((fe.is_dynamic() && te.is_dynamic()) || self.store_covariant(fe, te));
            }
        }
        match (self.class_index(from), self.class_index(to)) {
            (Some(a), Some(b)) => {
                (a != b || from != to) && self.is_subclass(a, b) && Self::ext_within(from, to)
            }
            _ => false,
        }
    }

    /// The array type (`target` or one of its members) that a value of
    /// `from`, an array or a tuple stored as an array, is used as without a
    /// copy: its elements are of supertypes with the same representation
    /// (subclasses, members of unions, object types of interfaces); for a
    /// mutable array, values written through it are checked against the
    /// elements' own types at run time (`tsl_mir::Inst::ArrayStoreCheck`).
    ///
    /// Also the interfaces (object types) its elements are used as with
    /// their properties read by name (design doc 11.17), to open.
    pub(crate) fn array_view(&mut self, from: Ty, target: Ty) -> Option<(Ty, Vec<Ty>)> {
        let elems = match from.kind() {
            TyKind::Object(_) => {
                from.tuple_array()?;
                from.tuple_fields()?
            }
            TyKind::Array(_) | TyKind::MatchArray(_) | TyKind::MatchIndices(_) => {
                vec![from.elem().expect("array type")]
            }
            // A union of arrays and tuples stored as arrays (`["a", "b"] |
            // ["c", "d"]`): as a read-only array of all their elements.
            _ if from.is_union() => {
                let mut all = Vec::new();
                for m in from.members() {
                    match m.kind() {
                        TyKind::Array(_) | TyKind::ReadonlyArray(_) => {
                            all.push(m.elem().expect("array type"))
                        }
                        TyKind::Object(_) if m.tuple_array().is_some() => {
                            all.extend(m.tuple_fields()?)
                        }
                        _ => return None,
                    }
                }
                all
            }
            _ => return None,
        };
        let union_of_arrays = from.is_union();
        let candidates: Vec<Ty> = target
            .members()
            .into_iter()
            .filter(|&t| {
                t != from
                    && matches!(t.kind_ref(), TyKind::Array(_) | TyKind::ReadonlyArray(_))
                    && (!union_of_arrays || t.is_readonly_array())
            })
            .collect();
        'arrays: for arr in candidates {
            let te = arr.elem().expect("array type");
            let readonly = arr.is_readonly_array();
            if !readonly && !elems.iter().all(|&x| x == te) && !self.store_target(te) {
                continue;
            }
            let mut opened = Vec::new();
            for &x in &elems {
                if x == te {
                    continue;
                }
                if !self.elem_upcasts(x, te, &mut opened)
                    || (!readonly && (x.is_dynamic() || !self.castable(x)))
                {
                    continue 'arrays;
                }
            }
            // (The interfaces of the elements' checks.)
            if !readonly {
                for &x in &elems {
                    for m in x.members() {
                        if m.is_structural() {
                            self.iface_id(m);
                        }
                    }
                }
            }
            return Some((arr, opened));
        }
        None
    }

    /// Whether every value of `x` is one of `te` with the same
    /// representation, used as it is.
    /// (Or as an object type whose properties are read by name, added to
    /// `opened`; see `implicit_open`.)
    /// Whether a function of type `from` may be used as one of type `to`
    /// as it is: the same parameters or supertypes of `to`'s with the
    /// same representation (see `elem_upcasts`), and the same result, a
    /// subtype with the same representation, or any where `to` returns
    /// `void`.
    fn fn_retypes(&mut self, from: Ty, to: Ty, opened: &mut Vec<Ty>) -> bool {
        let (Some((hp, hr)), Some((wp, wr))) = (from.signature(), to.signature()) else {
            return false;
        };
        if from == to
            || hp.len() != wp.len()
            || from.has_rest() != to.has_rest()
            || !(hr == wr || wr == Ty::Void || self.same_repr_subtype(hr, wr))
        {
            return false;
        }
        wp.iter()
            .zip(&hp)
            .all(|(&w, &h)| w == h || self.elem_upcasts(w, h, opened))
    }

    fn elem_upcasts(&mut self, x: Ty, te: Ty, opened: &mut Vec<Ty>) -> bool {
        if self.same_repr_subtype(x, te) {
            return true;
        }
        let targets = te.members();
        if !targets.iter().all(|t| t.is_reference()) {
            return false;
        }
        for m in x.members() {
            let fits = targets.iter().any(|&t| {
                t == m
                    || m.lit_within(t)
                    || self.upcasts_to(m, t)
                    || (t.is_structural()
                        && m.is_reference()
                        && !m.is_nullish()
                        && !crate::proto::is_builtin_impl(m)
                        && self.structural_mismatch(m, t) == Some(None))
            });
            if fits {
                continue;
            }
            if self.no_implicit_open || !m.is_structural() {
                return false;
            }
            let found = targets.iter().find_map(|&t| {
                if !t.is_structural() {
                    return None;
                }
                // (Optional properties the elements lack read by name as
                // `undefined`, as for one object, see `implicit_open`.)
                let mut missing = Vec::new();
                let mut more = Vec::new();
                (self.open_fit(m, t, &mut missing, &mut more, 0) && !more.is_empty())
                    .then_some(more)
            });
            match found {
                Some(more) => opened.extend(more),
                None => return false,
            }
        }
        true
    }

    /// The type of `t[index]` for a union `t` of tuples stored as arrays
    /// whose elements all have one representation: at a literal index in
    /// all of them, the union of their elements there; otherwise the union
    /// of all of their elements. With the array type `t` is read as.
    fn tuple_union_elem(&mut self, t: Ty, index: &ast::Expr) -> Option<(Ty, Ty)> {
        if !t.is_union() {
            return None;
        }
        let members = t.members();
        let mut all = Vec::new();
        for &m in &members {
            m.tuple_array()?;
            all.extend(m.tuple_fields()?);
        }
        let u = Ty::union(all.iter().copied());
        if !all.iter().all(|&e| self.same_repr_subtype(e, u)) {
            return None;
        }
        if let ast::ExprKind::Number { value, .. } = index.kind {
            let k = value as usize;
            if value >= 0.0 && value.fract() == 0.0 {
                let at: Option<Vec<Ty>> = members
                    .iter()
                    .map(|m| m.tuple_fields().and_then(|es| es.get(k).copied()))
                    .collect();
                if let Some(at) = at {
                    return Some((Ty::union(at), Ty::readonly_array(u)));
                }
            }
        }
        Some((u, Ty::readonly_array(u)))
    }

    /// Whether writes to arrays of `te` are checked at run time (see
    /// `tsl_mir::Inst::ArrayStoreCheck`), so that an array of subtypes
    /// may be used as one: not numbers, strings, arrays, functions or
    /// dictionaries.
    fn store_target(&self, te: Ty) -> bool {
        te.is_reference()
            && !te.is_nullish()
            && !matches!(
                te.kind_ref(),
                TyKind::Array(_)
                    | TyKind::ReadonlyArray(_)
                    | TyKind::MatchArray(_)
                    | TyKind::MatchIndices(_)
                    | TyKind::Dict(_)
                    | TyKind::Func(..)
            )
    }

    /// Whether an array of `fe` may be used as an array of `te` (a
    /// supertype with the same representation): writes through it are
    /// checked at run time against `fe` (see
    /// `tsl_mir::Inst::ArrayStoreCheck`), so `fe` must be checkable, and
    /// `te` a type whose arrays are checked (not numbers, arrays,
    /// functions or dictionaries; strings are, as an array of string
    /// literals may be used as one of `string`).
    pub(crate) fn store_covariant(&self, fe: Ty, te: Ty) -> bool {
        self.store_target(te)
            && !fe.is_dynamic()
            && self.same_repr_subtype(fe, te)
            && self.castable(fe)
    }

    /// Whether the extra properties of `to` (a `C & { ... }` type) are
    /// those of `from` or optional (`undefined` when absent), so that a
    /// value of `from` is one of `to`.
    pub(crate) fn ext_within(from: Ty, to: Ty) -> bool {
        let Some((_, want)) = to.ext_parts() else {
            return true;
        };
        let have = from.ext_parts().map(|p| p.1).unwrap_or_default();
        want.iter()
            .all(|(n, t)| have.iter().any(|(m, u)| m == n && u == t) || t.has_member(Ty::Undefined))
    }

    /// Whether every value of `from` is a value of `to` with the same
    /// representation: the same type, a literal of it, or references to
    /// subtypes of references (unions of references included).
    pub(crate) fn same_repr_subtype(&self, from: Ty, to: Ty) -> bool {
        if from == to || from.lit_within(to) {
            return true;
        }
        // References are `unknown` / `any` values as they are (see `coerce`).
        if matches!(to, Ty::Unknown | Ty::Any) {
            return from
                .members()
                .iter()
                .all(|m| m.is_reference() || m.is_dynamic());
        }
        // (A union stores references as they are, its other values boxed:
        // `O` is an `O | false | null` as it is.)
        let to_members = to.members();
        if !to_members.iter().any(|t| t.is_reference()) {
            return false;
        }
        from.members().iter().all(|&m| {
            m.is_reference()
                && to_members.iter().any(|&t| {
                    t == m
                        || m.lit_within(t)
                        || self.upcasts_to(m, t)
                        // (An object type, array or function as `object`, and
                        // `object` as `{}`: the same reference.)
                        || (t == Ty::AnyObject
                            && matches!(
                                m.kind_ref(),
                                hir::TyKind::Object(_)
                                    | hir::TyKind::Array(_)
                                    | hir::TyKind::Dict(_)
                                    | hir::TyKind::Interface(_)
                                    | hir::TyKind::Func(..)
                            ))
                        || (m == Ty::AnyObject
                            && matches!(t.kind_ref(), hir::TyKind::Object(fs) if fs.is_empty()))
                })
        })
    }

    fn class_by_name(&mut self, name: &ast::Ident) -> Option<usize> {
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
                for a in args {
                    self.check_expr(ctx, a, None);
                }
                return error_expr(span);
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
                    for a in args {
                        self.check_expr(ctx, a, None);
                    }
                    return error_expr(span);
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

    pub(crate) fn field_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        class: usize,
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        if let Some((fi, f)) = self.classes[class].field(&property.name) {
            let (ty, access, owner) = (f.ty, f.access, f.owner);
            self.check_access(ctx, access, owner, &property.name, property.span);
            return mk(
                ExprKind::Load(Place::Field {
                    object: Box::new(obj),
                    class: hir::ClassId(class as u32),
                    field: fi as u32,
                }),
                ty,
                span,
            );
        }
        if self.has_accessor(class, &property.name) {
            return self.getter_read(ctx, obj, class, property, span);
        }
        if let Some(m) = self.classes[class].method(&property.name).cloned() {
            self.check_access(ctx, m.access, m.owner, &property.name, property.span);
            return self.bound_method(obj, class, &m, span);
        }
        // A property of `C & { p?: T }` the class does not declare.
        if let Some((_, extra)) = obj.ty.ext_parts() {
            if let Some(&(_, t)) = extra.iter().find(|f| f.0 == property.name) {
                return self.ext_read(obj, &property.name, t, span);
            }
        }
        if self.classes[class]
            .generic_methods
            .iter()
            .any(|g| g.name == property.name)
        {
            self.error(
                codes::NOT_IMPLEMENTED,
                "using a generic method as a value is not implemented yet",
                property.span,
            );
        } else {
            self.error(
                codes::NO_PROPERTY,
                format!("type `{}` has no property `{}`", obj.ty, property.name),
                property.span,
            );
        }
        error_expr(span)
    }

    /// Property `name` of type `ty` that the class of `obj` does not declare
    /// (`(e as Error & { code?: string }).code`, `"code" in e`): read by
    /// name from the object and checked to be a `ty` (P2003, design doc
    /// 11.17).
    pub(crate) fn ext_read(&mut self, obj: hir::Expr, name: &str, ty: Ty, span: Span) -> hir::Expr {
        self.perf(
            codes::PERF_DYN_PROP,
            format!(
                "property `{name}` is not declared by `{}`; read by name at run time",
                obj.ty.without_ext()
            ),
            span,
            "declare the property in the class",
        );
        let key = Self::str_const(name, span);
        let read = self.any_prim(hir::InstPrim::ReflectProp, vec![obj, key], span);
        if ty.is_dynamic() {
            return self.coerce(read, ty);
        }
        self.narrow_expr(read, ty)
    }

    /// `Class.member` for static fields; `None` if `object` is not a class.
    pub(crate) fn static_member(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        if let Some(Binding::Enum(e)) = self.lookup(ctx, &id.name) {
            return Some(self.enum_member(e, property, span));
        }
        let Some(Binding::Class(c)) = self.lookup(ctx, &id.name) else {
            return None;
        };
        Some(match self.classes[c].statics.get(&property.name).copied() {
            Some(StaticMember::Field {
                global,
                access,
                owner,
                ..
            }) => {
                self.check_access(ctx, access, owner, &property.name, property.span);
                let ty = self.globals[global.0 as usize].ty.or_else(|| {
                    let t = self.static_field_ty(c, &property.name, global);
                    (t != Ty::Error).then_some(t)
                });
                match ty {
                    Some(ty) => mk(ExprKind::Load(Place::Global(global)), ty, span),
                    None => {
                        self.error(
                            codes::NEEDS_RETURN_TYPE,
                            format!(
                                "the type of `{}.{}` is not known yet; add a type annotation",
                                id.name, property.name
                            ),
                            span,
                        );
                        error_expr(span)
                    }
                }
            }
            Some(StaticMember::Method {
                func,
                access,
                owner,
            }) => {
                self.check_access(ctx, access, owner, &property.name, property.span);
                self.function_value(Binding::Func(func), span)
            }
            None if self.classes[c]
                .statics
                .contains_key(&getter(&property.name)) =>
            {
                let Some(StaticMember::Method {
                    func,
                    access,
                    owner,
                }) = self.classes[c]
                    .statics
                    .get(&getter(&property.name))
                    .copied()
                else {
                    return Some(error_expr(span));
                };
                self.check_access(ctx, access, owner, &property.name, property.span);
                let ret = self.method_ret(func, span);
                mk(
                    ExprKind::Call {
                        func,
                        args: Vec::new(),
                    },
                    ret,
                    span,
                )
            }
            None if property.name == "name" => {
                let short = crate::classval::short_class_name(&self.classes[c].name).to_string();
                mk(ExprKind::Const(Const::Str(short)), Ty::Str, span)
            }
            None => {
                self.error(
                    codes::NO_PROPERTY,
                    format!(
                        "class `{}` has no static member `{}`",
                        id.name, property.name
                    ),
                    property.span,
                );
                error_expr(span)
            }
        })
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
        let kind = if let Some(given) = self.filler_given(callee) {
            // Omitted arguments are filled in by the receiver's class, with
            // its own default values: through a vtable slot of its own when
            // a subclass overrides the method.
            if self.is_virtual(class, m.slot) {
                ExprKind::CallVirtual {
                    slot: self.filler_slot(class, &method.name, given),
                    args: all,
                }
            } else {
                ExprKind::Call {
                    func: callee,
                    args: all,
                }
            }
        } else if self.is_virtual(class, m.slot) {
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
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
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
}

impl Checker<'_> {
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
        let kind = if callee != func {
            ExprKind::Call {
                func: callee,
                args: all,
            }
        } else if self.is_virtual(class, slot) {
            ExprKind::CallVirtual { slot, args: all }
        } else {
            ExprKind::Call {
                func: self.direct_func(class, slot, func),
                args: all,
            }
        };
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

    /// When every member of a discriminated union `ty` has property `prop`
    /// (with differing types), finds a common discriminant field that
    /// separates the members: `(disc_name, disc_ty, result_ty, [(member,
    /// disc_values)])`.
    #[allow(clippy::type_complexity)]
    fn find_union_disc_field(
        &mut self,
        ty: Ty,
        shared: &[(String, Ty)],
        prop: &str,
    ) -> Option<(String, Ty, Ty, Vec<(Ty, Vec<hir::Const>)>)> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let mut field_tys = Vec::with_capacity(members.len());
        for &m in &members {
            let fields = self.fields_of(m)?;
            let (_, ft) = fields.into_iter().find(|(n, _)| n == prop)?;
            field_tys.push(ft);
        }
        for (disc_name, disc_ty) in shared {
            let mut per_member = Vec::with_capacity(members.len());
            let mut seen: Vec<hir::Const> = Vec::new();
            let mut ok = true;
            for &m in &members {
                let Some(vs) = self.discriminants.get(&(m, disc_name.clone())) else {
                    ok = false;
                    break;
                };
                if vs.is_empty() || vs.iter().any(|v| seen.contains(v)) {
                    ok = false;
                    break;
                }
                seen.extend(vs.iter().cloned());
                per_member.push((m, vs.clone()));
            }
            if ok {
                let result_ty = Ty::union(field_tys);
                return Some((disc_name.clone(), *disc_ty, result_ty, per_member));
            }
        }
        None
    }

    /// Reads a property present on every member of a discriminated union
    /// with different types by dispatching on the discriminant field.
    #[allow(clippy::type_complexity)]
    fn union_disc_field_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        common: Ty,
        plan: (String, Ty, Ty, Vec<(Ty, Vec<hir::Const>)>),
        property: &ast::Ident,
        span: Span,
    ) -> hir::Expr {
        let (disc_name, disc_ty, result_ty, members) = plan;
        let obj_ty = obj.ty;
        let u = ctx.add_local("#u", obj_ty);
        let let_u = hir::Stmt::Let {
            local: u,
            init: obj,
        };
        let load_u = || mk(ExprKind::Load(hir::Place::Local(u)), obj_ty, span);
        let disc_ident = ast::Ident {
            name: disc_name,
            span,
        };
        let narrowed_common = self.narrow_expr(load_u(), common);
        let Some(d_expr) = self.iface_field_read(narrowed_common, &disc_ident, span) else {
            return error_expr(span);
        };
        let d = ctx.add_local("#d", disc_ty);
        let let_d = hir::Stmt::Let {
            local: d,
            init: d_expr,
        };
        let mut acc: Option<hir::Expr> = None;
        for (m, vs) in members.into_iter().rev() {
            let narrowed = self.narrow_expr(load_u(), m);
            let val = if let Some(c) = self.class_index(m) {
                self.field_read(ctx, narrowed, c, property, span)
            } else if let Some(e) = self.iface_field_read(narrowed, property, span) {
                e
            } else {
                return error_expr(span);
            };
            let branch = self.coerce(val, result_ty);
            acc = Some(match acc {
                None => branch,
                Some(else_) => {
                    let mut cond: Option<hir::Expr> = None;
                    for v in vs {
                        let cmp = mk(
                            ExprKind::Compare {
                                op: hir::CmpOp::Eq,
                                lhs: Box::new(mk(
                                    ExprKind::Load(hir::Place::Local(d)),
                                    disc_ty,
                                    span,
                                )),
                                rhs: Box::new(mk(ExprKind::Const(v), disc_ty, span)),
                            },
                            Ty::Bool,
                            span,
                        );
                        cond = Some(match cond {
                            None => cmp,
                            Some(prev) => mk(
                                ExprKind::Logical {
                                    and: false,
                                    lhs: Box::new(prev),
                                    rhs: Box::new(cmp),
                                },
                                Ty::Bool,
                                span,
                            ),
                        });
                    }
                    mk(
                        ExprKind::Cond {
                            cond: Box::new(cond.expect("non-empty discriminants")),
                            then: Box::new(branch),
                            else_: Box::new(else_),
                        },
                        result_ty,
                        span,
                    )
                }
            });
        }
        mk(
            ExprKind::Seq {
                stmts: vec![let_u, let_d],
                value: Box::new(acc.expect("non-empty members")),
            },
            result_ty,
            span,
        )
    }
}

/// Whether `t` is or contains (as a union member or array element) an
/// interface or object type.
fn has_structural(t: Ty) -> bool {
    if t.is_union() {
        return t.members().into_iter().any(has_structural);
    }
    t.is_structural() || t.elem().is_some_and(has_structural)
}

/// Whether `converted` is `original` with only its static type changed (no
/// conversion node; empty `Seq` wrappers only keep a type).
pub(crate) fn same_value(original: &hir::Expr, converted: &hir::Expr) -> bool {
    fn strip(e: &hir::Expr) -> &hir::Expr {
        match &e.kind {
            ExprKind::Seq { stmts, value } if stmts.is_empty() => strip(value),
            _ => e,
        }
    }
    let (a, b) = (strip(original), strip(converted));
    std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind) && a.span == b.span
}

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

/// A read of an array element: as it is (a slot out of range or not
/// assigned yet is `undefined`, as in JavaScript, whatever the type).
pub(crate) fn checked_elem(read: hir::Expr) -> hir::Expr {
    read
}

/// A value of a string literal type (or a union of them) as a `string`,
/// for its properties and methods (the same representation).
fn str_literal_as_string(mut e: hir::Expr) -> hir::Expr {
    if e.ty.is_literal() && e.ty.widened() == Ty::Str {
        e.ty = Ty::Str;
    }
    e
}

/// The tuple types an array literal of `n` elements may be built as where
/// `expected` is expected: a tuple type, or the tuple members of a union
/// (`[number, number] | undefined`; those of `n` elements when any).
fn tuple_targets(expected: Option<Ty>, n: usize) -> Vec<Ty> {
    let Some(t) = expected else {
        return Vec::new();
    };
    let nonempty = |m: Ty| crate::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty());
    if crate::typeops::tuple_elems(t).is_some() {
        return if nonempty(t) { vec![t] } else { Vec::new() };
    }
    let tuples: Vec<Ty> = t.members().into_iter().filter(|&m| nonempty(m)).collect();
    if tuples.is_empty() || t.members().iter().any(|m| m.elem().is_some()) {
        return Vec::new();
    }
    let sized: Vec<Ty> = tuples
        .iter()
        .copied()
        .filter(|&m| crate::typeops::tuple_elems(m).is_some_and(|es| es.len() == n))
        .collect();
    if sized.is_empty() && tuples.len() == 1 {
        tuples
    } else {
        sized
    }
}

/// Whether `ty` has a union of several literals of one base (`Outcome`).
/// The numeric types only the prelude and extensions write (`i32`, `i64`,
/// `u8`, `f32`): user code has only `number` (design doc 1.3).
pub(crate) fn is_internal_numeric(t: Ty) -> bool {
    matches!(t, Ty::I32 | Ty::I64 | Ty::U8 | Ty::F32)
}

fn several_literals(ty: Ty) -> bool {
    ty.members()
        .iter()
        .any(|m| m.literals().is_some_and(|(_, v)| v.len() > 1))
}

/// Whether a value of type `ty` that is not a fresh literal keeps its
/// literal types where none is expected: a union of several literals, or a
/// declared union of literals and other types (a property
/// `lineHeight: number | "auto"` read or spread).
fn keeps_declared_literals(ty: Ty) -> bool {
    several_literals(ty)
        || (ty.is_union()
            && ty.members().iter().any(|m| m.is_literal())
            && ty
                .members()
                .iter()
                .any(|m| !m.is_literal() && !m.is_nullish()))
}

/// The one array type of union `t` (`T[] | null` for an optional parameter,
/// `string | T[]`, `T | RecursiveArray<T>`), else `t`: what an array
/// literal written for `t` is.
pub(crate) fn one_array_of(t: Ty) -> Ty {
    let mut arrays = t.members().into_iter().filter(|m| m.elem().is_some());
    match (arrays.next(), arrays.next()) {
        (Some(a), None) if t.is_union() => a,
        _ => t,
    }
}

/// `obj` about to be used as `access` says: a `TypeError` at run time when
/// it is `null` or `undefined` (whatever its static type, as in
/// JavaScript). Values that are never (literals, new objects) are left as
/// they are.
pub(crate) fn deref(obj: hir::Expr, access: hir::Access) -> hir::Expr {
    let fresh = matches!(
        obj.kind,
        ExprKind::New { .. }
            | ExprKind::ArrayLit(_)
            | ExprKind::ObjectLit { .. }
            | ExprKind::Concat(_)
            | ExprKind::Closure { .. }
            | ExprKind::DictNew(_)
            | ExprKind::Const(hir::Const::Str(_))
            | ExprKind::Deref { .. }
    );
    if fresh || !obj.ty.is_reference() || obj.ty.is_nullish() {
        return obj;
    }
    let (ty, span) = (obj.ty, obj.span);
    mk(
        ExprKind::Deref {
            expr: Box::new(obj),
            access,
        },
        ty,
        span,
    )
}
