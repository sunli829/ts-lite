//! The standard library's built-in objects (S1): `Math` and `Number`.
//!
//! `Math.f(x)` becomes [`ExprKind::Math`] (a single instruction for
//! `sqrt`, `floor`, `ceil`, `trunc`, `abs`, `min` and `max` in native
//! code); the constants are compile-time constants. A local or module
//! declaration named `Math` / `Number` takes precedence.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Intrinsic, Ty};
use tsl_syntax::ast;

use crate::{destructure::member, expr::error_expr, Checker, FnCtx};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn num(x: f64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::F64(x)), Ty::F64, span)
}

impl Checker<'_> {
    /// The built-in object `object` names (`Object`, `Array`), unless a
    /// declaration shadows it.
    pub(crate) fn builtin_object<'e>(&self, ctx: &FnCtx, object: &'e ast::Expr) -> Option<&'e str> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        let name = id.name.as_str();
        (matches!(name, "Object" | "Array") && self.lookup(ctx, name).is_none()).then_some(name)
    }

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

    /// `Math.PI`, `Number.MAX_SAFE_INTEGER`, `Symbol.dispose`, ...
    pub(crate) fn std_member(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
        // Well-known symbols (`Symbol.iterator`, `Symbol.dispose`, ...).
        if let ast::ExprKind::Ident(id) = &object.kind {
            if id.name == "Symbol"
                && matches!(self.lookup(ctx, "Symbol"), Some(crate::Binding::Func(_)))
                && matches!(
                    property.name.as_str(),
                    "iterator" | "asyncIterator" | "dispose" | "asyncDispose" | "toStringTag"
                )
            {
                let sym_obj = ast::Expr {
                    kind: ast::ExprKind::Ident(ast::Ident {
                        name: "__symbol".into(),
                        span: id.span,
                    }),
                    span: id.span,
                };
                if let Some(e) = self.static_member(ctx, &sym_obj, property, span) {
                    return Some(e);
                }
            }
        }
        let obj = self.builtin_object(ctx, object)?;
        self.error(
            codes::NO_PROPERTY,
            format!("`{obj}` has no property `{}`", property.name),
            property.span,
        );
        Some(error_expr(span))
    }

    /// `Object.keys(o)`, `Array.from(xs)`, ...
    pub(crate) fn std_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        // `Symbol.for(key)` / `Symbol.keyFor(sym)` and `BigInt.asIntN` /
        // `BigInt.asUintN`.
        if let ast::ExprKind::Ident(id) = &object.kind {
            if id.name == "Symbol"
                && matches!(self.lookup(ctx, "Symbol"), Some(crate::Binding::Func(_)))
                && matches!(property.name.as_str(), "for" | "keyFor")
            {
                return Some(self.call_prelude_static_ast(
                    ctx,
                    crate::prelude::PreludeClass::Symbol,
                    &property.name,
                    &[],
                    args,
                    span,
                ));
            }
            if id.name == "BigInt"
                && matches!(self.lookup(ctx, "BigInt"), Some(crate::Binding::Func(_)))
                && matches!(property.name.as_str(), "asIntN" | "asUintN")
            {
                return Some(self.call_prelude_static_ast(
                    ctx,
                    crate::prelude::PreludeClass::BigInt,
                    &property.name,
                    &[],
                    args,
                    span,
                ));
            }
        }
        let obj = self.builtin_object(ctx, object)?;
        let name = property.name.as_str();
        match obj {
            // The other `Object` functions are the prelude's `namespace
            // Object`; `assign` merges the types of object literals.
            "Object" if name == "assign" => return Some(self.object_assign(ctx, args, span)),
            "Object" => return None,
            "Array" => {
                return Some(self.array_static(ctx, name, property, type_args, args, span));
            }
            _ => {}
        }
        self.error(
            codes::NO_PROPERTY,
            format!("`{obj}` has no function `{name}`"),
            property.span,
        );
        for a in args {
            self.check_expr(ctx, a, None);
        }
        Some(error_expr(span))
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
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let obj = match self.proto_call(ctx, obj, method, args, span) {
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
        let saved = std::mem::take(&mut self.diags);
        self.coerce(mk(ExprKind::Const(Const::Null), from, Span::default()), to);
        let ok = self.diags.is_empty();
        self.diags = saved;
        ok
    }

    /// `__jsonParse<T>(text)` (the prelude's `JSON.parse<T>`): parses
    /// straight into `T`.
    pub(crate) fn json_parse(
        &mut self,
        ctx: &mut FnCtx,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let Some(args) = self.builtin_args(ctx, "JSON.parse", &[Ty::Str], 1, args, span) else {
            return error_expr(span);
        };
        let [t] = type_args else {
            self.error(
                codes::ARG_COUNT,
                "`__jsonParse` takes 1 type argument",
                span,
            );
            return error_expr(span);
        };
        let ty = self.resolve_type(t);
        if ty == Ty::Error {
            return error_expr(span);
        }
        let Some(into) = self.json_type(ty, &mut Vec::new(), span) else {
            return error_expr(span);
        };
        let text = args.into_iter().next().expect("one argument");
        mk(
            ExprKind::JsonParse {
                text: Box::new(text),
                into,
            },
            ty,
            span,
        )
    }

    /// What `JSON.parse<T>` parses into for type `ty` (`None` after an
    /// error): primitives, strings, arrays, object types and interfaces
    /// without methods, those with `null` / `undefined`, and `any`.
    /// `outer` holds the object types being built (for recursive types).
    fn json_type(&mut self, ty: Ty, outer: &mut Vec<Ty>, span: Span) -> Option<hir::JsonType> {
        let unsupported = |this: &mut Self, why: String| {
            this.error(
                codes::NOT_IMPLEMENTED,
                format!("`JSON.parse<{ty}>` is not supported: {why}"),
                span,
            );
            None
        };
        if ty.is_dynamic() {
            return Some(hir::JsonType::Any);
        }
        if ty.is_nullable() {
            let inner = ty.non_null();
            if inner == Ty::Never {
                return unsupported(self, "no non-null type".into());
            }
            let members = ty.members();
            let inner = self.json_type(inner, outer, span)?;
            return Some(hir::JsonType::OrNullish {
                inner: Box::new(inner),
                null: members.contains(&Ty::Null),
                undefined: members.contains(&Ty::Undefined),
            });
        }
        match ty.kind() {
            hir::TyKind::F64
            | hir::TyKind::F32
            | hir::TyKind::I32
            | hir::TyKind::I64
            | hir::TyKind::U8
            | hir::TyKind::Bool
            | hir::TyKind::Str => Some(hir::JsonType::Value(ty)),
            hir::TyKind::Array(elem) => {
                let e = self.json_type(elem, outer, span)?;
                Some(hir::JsonType::Array {
                    elem: Box::new(e),
                    elem_ty: elem,
                })
            }
            hir::TyKind::Object(_) | hir::TyKind::Interface(_) => {
                if let Some(i) = outer.iter().position(|t| *t == ty) {
                    return Some(hir::JsonType::Enclosing((outer.len() - 1 - i) as u32));
                }
                let members = self.members_of(ty)?;
                if let Some((m, ..)) = members.methods.first() {
                    return unsupported(self, format!("`{ty}` has method `{m}`"));
                }
                outer.push(ty);
                let mut fields = Vec::new();
                for (name, fty, _) in &members.fields {
                    let f = self.json_type(*fty, outer, span);
                    fields.push((name.clone(), f?));
                }
                outer.pop();
                let shape = Ty::object(
                    members
                        .fields
                        .iter()
                        .map(|(n, t, _)| (n.clone(), *t))
                        .collect(),
                );
                let order: Vec<String> = members.fields.iter().map(|f| f.0.clone()).collect();
                let class = self.shape_class(shape, &order);
                Some(hir::JsonType::Object {
                    class: hir::ClassId(class as u32),
                    fields,
                })
            }
            _ => unsupported(
                self,
                "only numbers, booleans, strings, arrays, object types and interfaces (and their unions with `null` / `undefined`) can be parsed into".into(),
            ),
        }
    }

    /// `Object.assign(target, ...sources)`: with an object literal target,
    /// the object literal with the sources spread into it; otherwise the
    /// sources' fields assigned to the target one by one (statically known
    /// sources) or at run time (`any` and dictionaries).
    pub(crate) fn object_assign(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let Some((target, sources)) = args.split_first() else {
            self.error(
                codes::ARG_COUNT,
                "`Object.assign` takes a target and sources",
                span,
            );
            return error_expr(span);
        };
        if let ast::ExprKind::Object(props) = &target.kind {
            let mut props = props.clone();
            for s in sources {
                let key = ast::Ident {
                    name: "...".into(),
                    span: s.span,
                };
                props.push((key, s.clone()));
            }
            let lit = ast::Expr {
                kind: ast::ExprKind::Object(props),
                span,
            };
            return self.check_expr(ctx, &lit, None);
        }
        let t = self.check_expr(ctx, target, None);
        let ty = t.ty;
        if ty == Ty::Error {
            for s in sources {
                self.check_expr(ctx, s, None);
            }
            return error_expr(span);
        }
        let mut stmts = Vec::new();
        let tgt = self.bind_temp(ctx, t, &mut stmts);
        let runtime_target = ty.is_dynamic() || ty.dict_value().is_some();
        for s in sources {
            let x = self.check_expr(ctx, s, None);
            let sty = x.ty;
            if sty == Ty::Error {
                continue;
            }
            let src = self.bind_temp(ctx, x, &mut stmts);
            let fields = if runtime_target || sty.is_dynamic() || sty.dict_value().is_some() {
                None
            } else {
                self.fields_of(sty)
            };
            let assigns: Vec<ast::Expr> = match fields {
                Some(fields) => fields
                    .iter()
                    .map(|(f, _)| ast::Expr {
                        kind: ast::ExprKind::Assign {
                            op: None,
                            target: Box::new(member(&tgt, f, s.span)),
                            value: Box::new(member(&src, f, s.span)),
                        },
                        span: s.span,
                    })
                    .collect(),
                None if sty.is_reference() || sty.is_dynamic() => {
                    // Dictionaries are read and written with their value
                    // type; other objects through `any`.
                    let (helper, value_ty) = match (ty.dict_value(), sty.dict_value()) {
                        (Some(t), Some(_)) => ("assignDict", Some(t)),
                        (Some(_), None) if !sty.is_dynamic() => {
                            // A statically known object into a dictionary.
                            let fields = self.fields_of(sty).unwrap_or_default();
                            for (f, _) in &fields {
                                let key = ast::Expr {
                                    kind: ast::ExprKind::Str(f.clone()),
                                    span: s.span,
                                };
                                let a = ast::Expr {
                                    kind: ast::ExprKind::Assign {
                                        op: None,
                                        target: Box::new(ast::Expr {
                                            kind: ast::ExprKind::Index {
                                                object: Box::new(tgt.clone()),
                                                index: Box::new(key),
                                                optional: false,
                                            },
                                            span: s.span,
                                        }),
                                        value: Box::new(member(&src, f, s.span)),
                                    },
                                    span: s.span,
                                };
                                let x = self.check_expr(ctx, &a, None);
                                stmts.push(hir::Stmt::Expr(x));
                            }
                            continue;
                        }
                        _ => {
                            // Copying a dictionary into an object, or reading
                            // an `unknown` value, needs the dynamic layer,
                            // which v1 drops (see the differences document).
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!("`Object.assign` cannot copy the properties of `{sty}` into `{ty}`"),
                                s.span,
                            );
                            continue;
                        }
                    };
                    let tgt_hir = self.check_expr(ctx, &tgt, None);
                    let src_hir = self.check_expr(ctx, &src, None);
                    let targs: Vec<Ty> = value_ty.into_iter().collect();
                    let call = self.call_prelude_static_hir(
                        crate::prelude::PreludeClass::Object,
                        helper,
                        &targs,
                        vec![tgt_hir, src_hir],
                        s.span,
                    );
                    stmts.push(hir::Stmt::Expr(call));
                    continue;
                }
                None => {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("`Object.assign` cannot copy the properties of `{sty}`"),
                        s.span,
                    );
                    continue;
                }
            };
            for a in &assigns {
                let x = self.check_expr(ctx, a, None);
                stmts.push(hir::Stmt::Expr(x));
            }
        }
        let value = self.check_expr(ctx, &tgt, None);
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        )
    }

    /// `Array.isArray(x)`, `Array.of(...)`, `Array.from(...)`.
    fn array_static(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let ex = |kind| ast::Expr { kind, span };
        let elem = type_args.first().map(|t| self.resolve_type(t));
        match (name, args) {
            ("isArray", [arg]) => {
                let x = self.check_expr(ctx, arg, None);
                let t = x.ty;
                if t == Ty::Error {
                    return error_expr(span);
                }
                let known = |v: bool, x: hir::Expr| {
                    mk(
                        ExprKind::Seq {
                            stmts: vec![hir::Stmt::Expr(x)],
                            value: Box::new(mk(ExprKind::Const(Const::Bool(v)), Ty::Bool, span)),
                        },
                        Ty::Bool,
                        span,
                    )
                };
                if t.elem().is_some() || crate::typeops::tuple_elems(t).is_some() {
                    return known(true, x);
                }
                if t.is_union() || t.is_dynamic() || t == Ty::Unknown {
                    let x = if t.is_union() {
                        x
                    } else {
                        self.coerce(x, Ty::Unknown)
                    };
                    return mk(
                        ExprKind::TypeTest {
                            expr: Box::new(x),
                            test: hir::TypeTest::Array,
                        },
                        Ty::Bool,
                        span,
                    );
                }
                known(false, x)
            }
            ("of", _) => {
                if args.is_empty() {
                    let lit = ex(ast::ExprKind::Array(Vec::new()));
                    self.check_expr(ctx, &lit, elem.map(Ty::array))
                } else {
                    self.call_prelude_static_ast(
                        ctx,
                        crate::prelude::PreludeClass::Array,
                        "of",
                        type_args,
                        args,
                        span,
                    )
                }
            }
            ("from", [src, rest @ ..]) if rest.len() <= 1 => {
                // Check whether `src` is an array-like `{ length: number }`
                // (works for both object literals and variables, not only
                // `{ length: n }` literals).
                let saved = std::mem::take(&mut self.diags);
                let probed_ty = self.check_expr(ctx, src, None).ty;
                self.diags = saved;
                let is_array_like = probed_ty != Ty::Error
                    && probed_ty != Ty::Str
                    && probed_ty.elem().is_none()
                    && crate::typeops::tuple_elems(probed_ty).is_none()
                    && self.iter_elem(probed_ty, src.span).is_none()
                    && self
                        .fields_of(probed_ty)
                        .is_some_and(|fs| fs.iter().any(|(k, t)| k == "length" && t.is_numeric()));
                if is_array_like {
                    let src_hir = self.check_expr(ctx, src, None);
                    return match rest.first() {
                        Some(f) => self
                            .call_prelude_static_with_first(
                                ctx,
                                crate::prelude::PreludeClass::Array,
                                "fromLength",
                                "Array.from",
                                src_hir,
                                type_args,
                                std::slice::from_ref(f),
                                span,
                            )
                            .unwrap_or_else(|_| error_expr(span)),
                        None => self.call_prelude_static_hir(
                            crate::prelude::PreludeClass::Array,
                            "fromLengthEmpty",
                            &[],
                            vec![src_hir],
                            span,
                        ),
                    };
                }
                // Anything iterable: `[...src]`, then `.map(f)`.
                let spread = ex(ast::ExprKind::Array(vec![ex(ast::ExprKind::Spread(
                    Box::new(src.clone()),
                ))]));
                let e = match rest.first() {
                    Some(f) => method_call(spread, "map", vec![f.clone()], span),
                    None => spread,
                };
                self.check_expr(ctx, &e, elem.map(Ty::array))
            }
            _ => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    format!("`Array.{name}` with these arguments is not supported"),
                    property.span,
                );
                for a in args {
                    self.check_expr(ctx, a, None);
                }
                error_expr(span)
            }
        }
    }

    /// `new Array<T>(...)`: with one numeric argument, `n` elements (zero,
    /// `false`, or `undefined` for `any`; ts-lite has no holes); otherwise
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
                    t if t.is_numeric() => self.literal(0.0, true, Some(t), span),
                    Ty::Bool => mk(ExprKind::Const(Const::Bool(false)), Ty::Bool, span),
                    Ty::Unknown => mk(ExprKind::Const(Const::Undefined), Ty::Unknown, span),
                    t => {
                        self.diags.push(
                            tsl_diagnostics::Diagnostic::error(
                                codes::NOT_IMPLEMENTED,
                                format!("`new Array<{t}>(n)` is not supported (ts-lite arrays have no holes)"),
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
        if property.name != "fill" || class.name != "Array" || self.lookup(ctx, "Array").is_some() {
            return None;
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

fn method_call(object: ast::Expr, name: &str, args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    ast::Expr {
        kind: ast::ExprKind::Call {
            optional: false,
            callee: Box::new(member(&object, name, span)),
            type_args: Vec::new(),
            args,
        },
        span,
    }
}
