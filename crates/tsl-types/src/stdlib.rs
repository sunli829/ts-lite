//! The standard library's built-in objects (S1): `Math` and `Number`.
//!
//! `Math.f(x)` becomes [`ExprKind::Math`] (a single instruction for
//! `sqrt`, `floor`, `ceil`, `trunc`, `abs`, `min` and `max` in native
//! code); the constants are compile-time constants. A local or module
//! declaration named `Math` / `Number` takes precedence.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Intrinsic, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, Checker, FnCtx};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn num(x: f64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::F64(x)), Ty::F64, span)
}

impl Checker<'_> {
    /// Whether `e` is `globalThis` (not shadowed).
    pub(crate) fn is_global_this(&self, ctx: &FnCtx, e: &ast::Expr) -> bool {
        matches!(&e.kind, ast::ExprKind::Ident(id) if id.name == "globalThis")
            && self.lookup(ctx, "globalThis").is_none()
    }

    /// `globalThis.x...` (a member, call, index or optional chain whose
    /// innermost object is `globalThis.x`): the same expression with `x`
    /// in its place, when `x` is not shadowed by a local variable.
    pub(crate) fn strip_global_this(&mut self, ctx: &FnCtx, e: &ast::Expr) -> Option<ast::Expr> {
        fn at_root(e: &ast::Expr) -> bool {
            matches!(&e.kind, ast::ExprKind::Member { object, .. }
                if matches!(&object.kind, ast::ExprKind::Ident(id) if id.name == "globalThis"))
        }
        fn root(e: &mut ast::Expr) -> Option<&mut ast::Expr> {
            if at_root(e) {
                return Some(e);
            }
            match &mut e.kind {
                ast::ExprKind::Member { object, .. } | ast::ExprKind::Index { object, .. } => {
                    root(object)
                }
                ast::ExprKind::Call { callee, .. } => root(callee),
                ast::ExprKind::Chain(inner) => root(inner),
                _ => None,
            }
        }
        // A cheap test first: only chains are rewritten.
        if !matches!(
            e.kind,
            ast::ExprKind::Member { .. }
                | ast::ExprKind::Index { .. }
                | ast::ExprKind::Call { .. }
                | ast::ExprKind::Chain(_)
        ) {
            return None;
        }
        let mut out = e.clone();
        let r = root(&mut out)?;
        let ast::ExprKind::Member {
            object, property, ..
        } = &r.kind
        else {
            return None;
        };
        if !self.is_global_this(ctx, object) {
            return None;
        }
        let local = ctx.scopes.iter().any(|s| s.contains_key(&property.name));
        if local {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "`globalThis.{0}` where `{0}` is shadowed by a local variable is not supported",
                    property.name
                ),
                property.span,
            );
            return None;
        }
        r.kind = ast::ExprKind::Ident(property.clone());
        Some(out)
    }

    /// `Symbol.for(key)` (the qualified name `Symbol.for` of the prelude's
    /// `Symbol`): `for` cannot name a member of a namespace, so the
    /// prelude declares it as `__symbol.for`.
    pub(crate) fn symbol_for_call(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let ns = name.name.strip_suffix(".for")?;
        let sym = self.prelude_get("Symbol")?;
        if self.module_get(ns) != Some(sym) {
            return None;
        }
        Some(self.call_prelude_static_ast(
            ctx,
            crate::prelude::PreludeClass::Symbol,
            "for",
            &[],
            args,
            span,
        ))
    }

    pub(crate) fn intrinsic(
        &mut self,
        op: Intrinsic,
        args: Vec<hir::Expr>,
        ty: Ty,
        span: Span,
    ) -> hir::Expr {
        mk(ExprKind::Intrinsic { op, args }, ty, span)
    }

    /// An absent optional `number` argument (NaN) or string argument
    /// (`undefined`).
    fn absent(ty: Ty, span: Span) -> hir::Expr {
        if ty == Ty::Str {
            mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span)
        } else {
            num(f64::NAN, span)
        }
    }

    /// Checks `args` against parameters of types `params` (the first
    /// `required` must be given); absent ones are filled in.
    pub(crate) fn builtin_args(
        &mut self,
        ctx: &mut FnCtx,
        what: &str,
        params: &[Ty],
        required: usize,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<Vec<hir::Expr>> {
        if args.len() < required || args.len() > params.len() {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`{what}` takes {} argument{} but {} were given",
                    if required == params.len() {
                        format!("{required}")
                    } else {
                        format!("{required} to {}", params.len())
                    },
                    if params.len() == 1 { "" } else { "s" },
                    args.len()
                ),
                span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return None;
        }
        let mut out = Vec::new();
        for (i, &t) in params.iter().enumerate() {
            out.push(match args.get(i) {
                Some(a) => self.check_expr_coerce(ctx, a, t),
                None => Self::absent(t, span),
            });
        }
        Some(out)
    }

    /// Methods of strings and numbers; `Err` gives the receiver back when
    /// there is no such method.
    pub(crate) fn builtin_method(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let obj = match self.proto_call(ctx, obj, method, type_args, args, span) {
            Ok(e) => return Ok(e),
            Err(obj) => obj,
        };
        let name = method.name.as_str();
        let (n, s) = (Ty::F64, Ty::Str);
        // Array methods are in `prelude/array.ts`.
        if obj.ty.elem().is_some() {
            return Err(obj);
        }
        if obj.ty != Ty::Str {
            return Err(obj);
        }
        // Patterns other than string literals (regular expressions) and
        // replacement functions (C6b).
        let mut pre = Vec::new();
        let plain_args;
        let mut obj = obj;
        let mut args = args;
        let literal = |a: &ast::Expr| matches!(a.kind, ast::ExprKind::Str(_));
        let patterned = matches!(
            name,
            "match" | "matchAll" | "search" | "replace" | "replaceAll" | "split"
        ) && !args.is_empty()
            && !(literal(&args[0])
                && matches!(name, "replace" | "replaceAll" | "split")
                && args
                    .get(1)
                    .is_none_or(|r| !matches!(r.kind, ast::ExprKind::Lambda(_))));
        if patterned {
            match self.string_pattern_call(ctx, obj, name, args, span) {
                crate::regexp::PatternCall::Done(e) => return Ok(e),
                crate::regexp::PatternCall::Plain {
                    obj: o,
                    args: a,
                    stmts,
                } => {
                    obj = o;
                    plain_args = a;
                    args = &plain_args;
                    pre = stmts;
                }
            }
        }
        use Intrinsic as I;
        // The methods taking regular expressions (the others are in
        // `prelude/string.ts`).
        let (op, params, required, ret): (Intrinsic, &[Ty], usize, Ty) = match name {
            "split" => (I::StrSplit, &[s, n], 0, Ty::array(Ty::Str)),
            "replace" => (I::StrReplace, &[s, s], 2, s),
            "replaceAll" => (I::StrReplaceAll, &[s, s], 2, s),
            _ => return Err(obj),
        };
        let Some(mut rest) = self.builtin_args(ctx, name, params, required, args, span) else {
            return Ok(error_expr(span));
        };
        rest.insert(0, obj);
        let e = self.intrinsic(op, rest, ret, span);
        if !pre.is_empty() {
            let ty = e.ty;
            return Ok(mk(
                ExprKind::Seq {
                    stmts: pre,
                    value: Box::new(e),
                },
                ty,
                span,
            ));
        }
        Ok(e)
    }

    /// Whether a value of type `from` can be coerced to `to` without error.
    pub(crate) fn can_coerce_to(&mut self, from: Ty, to: Ty) -> bool {
        if from == to || from == Ty::Never || to == Ty::Unknown {
            return true;
        }
        // (Warnings about dynamic paths do not count; interfaces opened by
        // the trial conversion stay closed.)
        let opened = self.opened_ifaces.len();
        let (_, diags) = crate::prof("can_coerce_to", || {
            self.speculate(|c| {
                c.coerce(mk(ExprKind::Const(Const::Null), from, Span::default()), to)
            })
        });
        self.opened_ifaces.truncate(opened);
        let ok = !diags
            .iter()
            .any(|d| d.severity == tsl_diagnostics::Severity::Error);
        ok
    }

    /// The index of the description of `ty` in `hir::Program::types`
    /// (the type-reflection primitive, `hir::Prim::TypeOf`), added on
    /// first use. Types the runtime library cannot build values of are
    /// described as `Other` with the reason.
    pub(crate) fn type_desc(&mut self, ty: Ty) -> u32 {
        if let Some(&i) = self.type_descs.get(&ty) {
            return i;
        }
        // Reserved first, so recursive types refer back to it.
        let id = self.types.len() as u32;
        self.types.push(hir::TypeDesc::Unknown);
        self.type_descs.insert(ty, id);
        let other = |why: String| hir::TypeDesc::Other {
            name: ty.to_string(),
            why,
        };
        let desc = if ty == Ty::Unknown || ty == Ty::Any {
            hir::TypeDesc::Unknown
        } else if let Some(arr) = ty.tuple_array() {
            // (A tuple stored as an array.)
            let elem = arr.elem().expect("array type");
            hir::TypeDesc::Array {
                elem: self.type_desc(elem),
                elem_ty: elem,
            }
        } else if ty.is_nullable() {
            let inner = ty.non_null();
            if inner == Ty::Never {
                other("no non-null type".into())
            } else {
                let members = ty.members();
                hir::TypeDesc::OrNullish {
                    inner: self.type_desc(inner),
                    null: members.contains(&Ty::Null),
                    undefined: members.contains(&Ty::Undefined),
                }
            }
        } else {
            match ty.kind() {
                hir::TyKind::F64
                | hir::TyKind::F32
                | hir::TyKind::I32
                | hir::TyKind::I64
                | hir::TyKind::U8
                | hir::TyKind::Bool
                | hir::TyKind::Str => hir::TypeDesc::Value(ty),
                hir::TyKind::Literal(base, values) if base == Ty::Str => hir::TypeDesc::StrIn(
                    values
                        .into_iter()
                        .filter_map(|v| match v {
                            hir::Lit::Str(s) => Some(s),
                            _ => None,
                        })
                        .collect(),
                ),
                hir::TyKind::Array(elem) => hir::TypeDesc::Array {
                    elem: self.type_desc(elem),
                    elem_ty: elem,
                },
                hir::TyKind::Dict(value) => hir::TypeDesc::Dict {
                    value: self.type_desc(value),
                    value_ty: value,
                },
                hir::TyKind::Union(members) => {
                    hir::TypeDesc::Union(members.into_iter().map(|m| self.type_desc(m)).collect())
                }
                hir::TyKind::Object(_) | hir::TyKind::Interface(_) => {
                    match self.members_of(ty) {
                        None => other("its members are not known".into()),
                        Some(members) => {
                            // Properties a class implements with accessors
                            // (`get#p` / `set#p`) are properties here too.
                            let mut all = members.fields.clone();
                            let mut method = None;
                            for (name, params, ret) in &members.methods {
                                if let Some(p) = name.strip_prefix("get#").filter(|_| params.is_empty()) {
                                    if !all.iter().any(|f| f.0 == p) {
                                        all.push((p.to_owned(), *ret, false));
                                    }
                                } else if !name.starts_with("set#") {
                                    method.get_or_insert(name.clone());
                                }
                            }
                            if let Some(m) = method {
                                other(format!("`{ty}` has method `{m}`"))
                            } else {
                                let fields = all
                                    .iter()
                                    .map(|(name, fty, _)| (name.clone(), self.type_desc(*fty)))
                                    .collect();
                                let shape = Ty::object(
                                    all.iter().map(|(n, t, _)| (n.clone(), *t)).collect(),
                                );
                                let order: Vec<String> = all.iter().map(|f| f.0.clone()).collect();
                                let class = self.shape_class(shape, &order);
                                hir::TypeDesc::Object {
                                    class: hir::ClassId(class as u32),
                                    fields,
                                }
                            }
                        }
                    }
                }
                _ => other(
                    "only numbers, booleans, strings, string literal types, arrays, records, object types, interfaces and their unions are described".into(),
                ),
            }
        };
        self.types[id as usize] = desc;
        id
    }

    /// `new Array<T>(...)`: with one numeric argument, `n` elements, all
    /// `undefined` (ts-lite has no holes); otherwise
    /// an array of the arguments. `new Array(n).fill(v)` is rewritten
    /// before (see `array_fill`).
    pub(crate) fn new_array(
        &mut self,
        ctx: &mut FnCtx,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let ex = |kind| ast::Expr { kind, span };
        let elem = match type_args.first() {
            Some(t) => self.resolve_type(t),
            None => match expected.and_then(|t| t.non_null().elem()) {
                Some(t) => t,
                None => {
                    self.error(
                        codes::CANNOT_INFER,
                        "cannot infer the element type of `new Array`",
                        span,
                    );
                    for a in args {
                        self.check_expr(ctx, a, None);
                    }
                    return error_expr(span);
                }
            },
        };
        if elem == Ty::Error {
            return error_expr(span);
        }
        if let [n] = args {
            let mut stmts = Vec::new();
            let x = self.check_expr(ctx, n, None);
            if x.ty.is_numeric() {
                let zero = match elem {
                    // (Slots not assigned yet are `undefined`, in the
                    // element's representation.)
                    t if t.repr() == Ty::F64 || t.repr() == Ty::Bool => {
                        mk(ExprKind::Const(Const::Undefined), t, span)
                    }
                    t if t.is_numeric() => self.literal(0.0, true, Some(t), span),
                    Ty::Unknown => mk(ExprKind::Const(Const::Undefined), Ty::Unknown, span),
                    // Elements that may be `undefined` (or `null`): that value.
                    t if t.members().contains(&Ty::Undefined) => {
                        mk(ExprKind::Const(Const::Undefined), t, span)
                    }
                    t if t.members().contains(&Ty::Null) => {
                        mk(ExprKind::Const(Const::Null), t, span)
                    }
                    // References (`string[]`, objects): slots not assigned yet
                    // (read with a check, see `checked_elem`).
                    t if t.is_reference() && !t.is_dynamic() => {
                        mk(ExprKind::Const(Const::Undefined), t, span)
                    }
                    t => {
                        self.diags.push(
                            tsl_diagnostics::Diagnostic::error(
                                codes::NOT_IMPLEMENTED,
                                format!("`new Array<{t}>(n)` is not supported"),
                            )
                            .with_span(span)
                            .with_help("use `new Array<T>(n).fill(value)` or `Array.from({ length: n }, f)`"),
                        );
                        return error_expr(span);
                    }
                };
                return self.call_prelude_static_hir(
                    crate::prelude::PreludeClass::Array,
                    "newFilled",
                    &[elem],
                    vec![x, zero],
                    span,
                );
            }
            let v = self.bind_temp(ctx, x, &mut stmts);
            let value = self.check_expr(
                ctx,
                &ex(ast::ExprKind::Array(vec![v])),
                Some(Ty::array(elem)),
            );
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
        self.check_expr(
            ctx,
            &ex(ast::ExprKind::Array(args.to_vec())),
            Some(Ty::array(elem)),
        )
    }

    /// `new Array<T>(n).fill(v)` -> `__Array.newFilled<T>(n, v)` directly in
    /// HIR.
    pub(crate) fn array_fill(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<hir::Expr> {
        let ast::ExprKind::Call { callee, args, .. } = &e.kind else {
            return None;
        };
        let [v] = args.as_slice() else {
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
        let ast::ExprKind::New {
            class,
            type_args,
            args: new_args,
        } = &object.kind
        else {
            return None;
        };
        let [n] = new_args.as_slice() else {
            return None;
        };
        if property.name != "fill"
            || class.name != "Array"
            || !matches!(
                self.lookup(ctx, "Array"),
                None | Some(crate::Binding::Namespace(_))
            )
        {
            return None;
        }
        // (Without type arguments, the elements are those of the expected
        // array type: `const t: (number | undefined)[] = new
        // Array(n).fill(undefined)`.)
        if type_args.is_empty() {
            let elem = self
                .call_expected
                .filter(|(s, _)| *s == e.span)
                .and_then(|(_, t)| {
                    let mut arrays = t.members().into_iter().filter_map(|m| m.elem());
                    match (arrays.next(), arrays.next()) {
                        (Some(a), None) => Some(a),
                        _ => None,
                    }
                });
            if let Some(elem) = elem {
                self.call_expected = None;
                let count = self.check_expr(ctx, n, None);
                let count = self.coerce(count, Ty::F64);
                let value = self.check_expr_coerce(ctx, v, elem);
                return Some(self.call_prelude_static_hir(
                    crate::prelude::PreludeClass::Array,
                    "newFilled",
                    &[elem],
                    vec![count, value],
                    e.span,
                ));
            }
        }
        Some(self.call_prelude_static_ast(
            ctx,
            crate::prelude::PreludeClass::Array,
            "newFilled",
            type_args,
            &[n.clone(), v.clone()],
            e.span,
        ))
    }
}
