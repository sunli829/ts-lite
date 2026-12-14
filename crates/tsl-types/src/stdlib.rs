//! The standard library's built-in objects (S1): `Math` and `Number`.
//!
//! `Math.f(x)` becomes [`ExprKind::Math`] (a single instruction for
//! `sqrt`, `floor`, `ceil`, `trunc`, `abs`, `min` and `max` in native
//! code); the constants are compile-time constants. A local or module
//! declaration named `Math` / `Number` takes precedence.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Intrinsic, MathOp, Ty};
use tsl_syntax::ast;

use crate::{
    destructure::{member, name_expr},
    expr::error_expr,
    prelude::PreludeClass,
    typeops::tuple_type,
    Checker, FnCtx,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn num(x: f64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::F64(x)), Ty::F64, span)
}

impl Checker<'_> {
    /// The built-in object `object` names (`Math`, `Number`), unless a
    /// declaration shadows it.
    pub(crate) fn builtin_object<'e>(&self, ctx: &FnCtx, object: &'e ast::Expr) -> Option<&'e str> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        let name = id.name.as_str();
        (matches!(
            name,
            "Math" | "Number" | "String" | "console" | "Object" | "performance" | "Array"
        ) && self.lookup(ctx, name).is_none())
        .then_some(name)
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
        use std::f64::consts as c;
        let value = match (obj, property.name.as_str()) {
            ("Math", "PI") => c::PI,
            ("Math", "E") => c::E,
            ("Math", "LN2") => c::LN_2,
            ("Math", "LN10") => c::LN_10,
            ("Math", "LOG2E") => c::LOG2_E,
            ("Math", "LOG10E") => c::LOG10_E,
            ("Math", "SQRT2") => c::SQRT_2,
            ("Math", "SQRT1_2") => c::FRAC_1_SQRT_2,
            ("Number", "MAX_SAFE_INTEGER") => 9007199254740991.0,
            ("Number", "MIN_SAFE_INTEGER") => -9007199254740991.0,
            ("Number", "EPSILON") => f64::EPSILON,
            ("Number", "MAX_VALUE") => f64::MAX,
            ("Number", "MIN_VALUE") => 5e-324,
            ("Number", "POSITIVE_INFINITY") => f64::INFINITY,
            ("Number", "NEGATIVE_INFINITY") => f64::NEG_INFINITY,
            ("Number", "NaN") => f64::NAN,
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`{obj}` has no property `{}`", property.name),
                    property.span,
                );
                return Some(error_expr(span));
            }
        };
        Some(num(value, span))
    }

    /// `Math.f(args)`, `Number.isInteger(x)`, ...
    pub(crate) fn std_call(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        if let Some(e) = self.promise_tuple(ctx, object, property, args, span) {
            return Some(e);
        }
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
            if id.name == "JSON"
                && property.name == "parse"
                && args.len() == 2
                && matches!(self.lookup(ctx, "JSON"), Some(crate::Binding::Class(_)))
            {
                return Some(self.call_prelude_static_ast(
                    ctx,
                    crate::prelude::PreludeClass::Json,
                    "__parseRevived",
                    &[],
                    args,
                    span,
                ));
            }
        }
        let obj = self.builtin_object(ctx, object)?;
        let name = property.name.as_str();
        match obj {
            "Number" if matches!(name, "parseInt" | "parseFloat") => {
                return Some(self.parse_number(ctx, name, args, span));
            }
            "Number" => return Some(self.number_call(ctx, name, property, args, span)),
            "String" => return Some(self.string_static(ctx, name, property, args, span)),
            "console" => return Some(self.console(ctx, name, property, args, span)),
            "Object" => return Some(self.object_static(ctx, name, property, args, span)),
            "Array" => {
                return Some(self.array_static(ctx, name, property, type_args, args, span));
            }
            "performance" if name == "now" && args.is_empty() => {
                return Some(self.intrinsic(Intrinsic::PerfNow, Vec::new(), Ty::F64, span));
            }
            _ => {}
        }
        let Some((op, arity)) = MathOp::by_name(name) else {
            self.error(
                codes::NO_PROPERTY,
                format!("`Math` has no function `{name}`"),
                property.span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return Some(error_expr(span));
        };
        let vals: Vec<hir::Expr> = args
            .iter()
            .map(|a| self.check_expr_coerce(ctx, a, Ty::F64))
            .collect();
        // `min`, `max` and `hypot` take any number of operands.
        if matches!(op, MathOp::Min | MathOp::Max | MathOp::Hypot) {
            let mut it = vals.into_iter();
            let Some(first) = it.next() else {
                return Some(num(
                    match op {
                        MathOp::Min => f64::INFINITY,
                        MathOp::Max => f64::NEG_INFINITY,
                        _ => 0.0,
                    },
                    span,
                ));
            };
            let one = it.len() == 0;
            let mut acc = first;
            if one && op == MathOp::Hypot {
                // hypot(x) is |x|.
                return Some(mk(
                    ExprKind::Math {
                        op: MathOp::Abs,
                        args: vec![acc],
                    },
                    Ty::F64,
                    span,
                ));
            }
            if one {
                // min(x) / max(x) is x (as a number).
                return Some(acc);
            }
            for v in it {
                acc = mk(
                    ExprKind::Math {
                        op,
                        args: vec![acc, v],
                    },
                    Ty::F64,
                    span,
                );
            }
            return Some(acc);
        }
        if vals.len() != arity {
            self.error(
                codes::ARG_COUNT,
                format!(
                    "`Math.{name}` takes {arity} argument{} but {} were given",
                    if arity == 1 { "" } else { "s" },
                    vals.len()
                ),
                span,
            );
            return Some(error_expr(span));
        }
        Some(mk(ExprKind::Math { op, args: vals }, Ty::F64, span))
    }

    fn number_call(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let [arg] = args else {
            self.error(
                codes::ARG_COUNT,
                format!("`Number.{name}` takes 1 argument"),
                span,
            );
            return error_expr(span);
        };
        let x = self.check_expr_coerce(ctx, arg, Ty::F64);
        match name {
            "isNaN" | "isFinite" | "isInteger" | "isSafeInteger" => {
                self.number_test(ctx, name, x, span)
            }
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`Number` has no function `{name}`"),
                    property.span,
                );
                error_expr(span)
            }
        }
    }

    /// `isNaN(x)`, `isFinite(x)`, `Number.isInteger(x)`, ... on a `number`:
    /// written with comparisons on a temporary.
    pub(crate) fn number_test(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        x: hir::Expr,
        span: Span,
    ) -> hir::Expr {
        let local = ctx.add_local("#num", x.ty);
        let load = || mk(ExprKind::Load(hir::Place::Local(local)), Ty::F64, span);
        let cmp = |op, a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Compare {
                    op,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::Bool,
                span,
            )
        };
        let sub = |a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Binary {
                    op: hir::BinOp::Sub,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::F64,
                span,
            )
        };
        // x - x is 0 exactly for finite x.
        let finite = cmp(hir::CmpOp::Eq, sub(load(), load()), num(0.0, span));
        let and = |a: hir::Expr, b: hir::Expr| {
            mk(
                ExprKind::Logical {
                    and: true,
                    lhs: Box::new(a),
                    rhs: Box::new(b),
                },
                Ty::Bool,
                span,
            )
        };
        let integer = || {
            cmp(
                hir::CmpOp::Eq,
                mk(
                    ExprKind::Math {
                        op: MathOp::Trunc,
                        args: vec![load()],
                    },
                    Ty::F64,
                    span,
                ),
                load(),
            )
        };
        let test = match name {
            "isNaN" => cmp(hir::CmpOp::Ne, load(), load()),
            "isFinite" => finite,
            "isInteger" => and(finite, integer()),
            _ => {
                let abs = mk(
                    ExprKind::Math {
                        op: MathOp::Abs,
                        args: vec![load()],
                    },
                    Ty::F64,
                    span,
                );
                and(
                    and(finite, integer()),
                    cmp(hir::CmpOp::Le, abs, num(9007199254740991.0, span)),
                )
            }
        };
        mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Let { local, init: x }],
                value: Box::new(test),
            },
            Ty::Bool,
            span,
        )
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

    /// A `number` that is NaN only when there is no value, as
    /// `number | undefined`: `(#x = e, #x === #x ? #x : undefined)`.
    fn nan_to_undefined(&mut self, ctx: &mut FnCtx, e: hir::Expr) -> hir::Expr {
        let span = e.span;
        let ty = Ty::union([Ty::F64, Ty::Undefined]);
        let mut stmts = Vec::new();
        let x = self.temp(ctx, e, &mut stmts);
        let present = mk(
            ExprKind::Compare {
                op: hir::CmpOp::Eq,
                lhs: Box::new(x.clone()),
                rhs: Box::new(x.clone()),
            },
            Ty::Bool,
            span,
        );
        let value = self.coerce(x, ty);
        let cond = mk(
            ExprKind::Cond {
                cond: Box::new(present),
                then: Box::new(value),
                else_: Box::new(mk(ExprKind::Const(Const::Undefined), ty, span)),
            },
            ty,
            span,
        );
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(cond),
            },
            ty,
            span,
        )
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
        let name = method.name.as_str();
        let (n, s) = (Ty::F64, Ty::Str);
        if obj.ty.is_numeric() {
            let (op, params): (Intrinsic, &[Ty]) = match name {
                "toString" => (Intrinsic::NumToString, &[n]),
                "toFixed" => (Intrinsic::NumToFixed, &[n]),
                _ => return Err(obj),
            };
            let Some(mut rest) = self.builtin_args(ctx, name, params, 0, args, span) else {
                return Ok(error_expr(span));
            };
            let x = self.coerce(obj, Ty::F64);
            rest.insert(0, x);
            return Ok(self.intrinsic(op, rest, Ty::Str, span));
        }
        if obj.ty == Ty::Bool && name == "toString" && args.is_empty() {
            return Ok(self.stringify(ctx, obj));
        }
        if let Some(elem) = obj.ty.elem() {
            if name == "concat" {
                return Ok(self.array_concat(ctx, obj, elem, args, span));
            }
            // `xs.f(args)` dispatches directly to `class __Array` static
            // methods in HIR (prelude/array.ts); `reduce` without an initial
            // value uses `reduce1`, `sort()` without a comparator uses `sort0`.
            let target = match name {
                "reduce" | "reduceRight" if args.len() == 1 => format!("{name}1"),
                "sort" if args.is_empty() => "sort0".to_string(),
                "flat" if elem.elem().is_none() => return Err(obj),
                "of" | "newFilled" | "fromLength" | "fromLengthEmpty" | "keys" => return Err(obj),
                _ => name.to_string(),
            };
            return self.call_prelude_static_with_first(
                ctx,
                crate::prelude::PreludeClass::Array,
                &target,
                name,
                obj,
                &[],
                args,
                span,
            );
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
        let optional_str = Ty::union([Ty::Str, Ty::Undefined]);
        let (op, params, required, ret): (Intrinsic, &[Ty], usize, Ty) = match name {
            "toString" | "valueOf" if args.is_empty() => return Ok(obj),
            "concat" => {
                let mut parts = vec![obj];
                for a in args {
                    let x = self.check_expr(ctx, a, None);
                    parts.push(self.stringify(ctx, x));
                }
                return Ok(mk(ExprKind::Concat(parts), Ty::Str, span));
            }
            "charAt" => (I::StrCharAt, &[n], 0, s),
            "charCodeAt" => (I::StrCharCodeAt, &[n], 0, n),
            "codePointAt" => (I::StrCodePointAt, &[n], 1, n),
            "at" => (I::StrAt, &[n], 1, optional_str),
            "indexOf" => (I::StrIndexOf, &[s, n], 1, n),
            "lastIndexOf" => (I::StrLastIndexOf, &[s, n], 1, n),
            "includes" => (I::StrIncludes, &[s, n], 1, Ty::Bool),
            "startsWith" => (I::StrStartsWith, &[s, n], 1, Ty::Bool),
            "endsWith" => (I::StrEndsWith, &[s, n], 1, Ty::Bool),
            "slice" => (I::StrSlice, &[n, n], 0, s),
            "substring" => (I::StrSubstring, &[n, n], 1, s),
            "toUpperCase" | "toLocaleUpperCase" => (I::StrUpper, &[], 0, s),
            "toLowerCase" | "toLocaleLowerCase" => (I::StrLower, &[], 0, s),
            "trim" => (I::StrTrim, &[], 0, s),
            "trimStart" | "trimLeft" => (I::StrTrimStart, &[], 0, s),
            "trimEnd" | "trimRight" => (I::StrTrimEnd, &[], 0, s),
            "padStart" => (I::StrPadStart, &[n, s], 1, s),
            "padEnd" => (I::StrPadEnd, &[n, s], 1, s),
            "repeat" => (I::StrRepeat, &[n], 1, s),
            "split" => (I::StrSplit, &[s, n], 0, Ty::array(Ty::Str)),
            "replace" => (I::StrReplace, &[s, s], 2, s),
            "replaceAll" => (I::StrReplaceAll, &[s, s], 2, s),
            "localeCompare" => (I::StrCompare, &[s], 1, n),
            _ => return Err(obj),
        };
        let Some(mut rest) = self.builtin_args(ctx, name, params, required, args, span) else {
            return Ok(error_expr(span));
        };
        rest.insert(0, obj);
        let e = self.intrinsic(op, rest, ret, span);
        if op == I::StrCodePointAt {
            return Ok(self.nan_to_undefined(ctx, e));
        }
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

    /// `parseInt(s, radix?)` / `parseFloat(s)`.
    pub(crate) fn parse_number(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let (op, params): (Intrinsic, &[Ty]) = if name == "parseInt" {
            (Intrinsic::ParseInt, &[Ty::Str, Ty::F64])
        } else {
            (Intrinsic::ParseFloat, &[Ty::Str])
        };
        // The argument is converted to a string, as in JavaScript.
        let Some(first) = args.first() else {
            self.error(codes::ARG_COUNT, format!("`{name}` takes a string"), span);
            return error_expr(span);
        };
        let x = self.check_expr(ctx, first, None);
        let x = self.stringify(ctx, x);
        let Some(mut rest) = self.builtin_args(ctx, name, &params[1..], 0, &args[1..], span) else {
            return error_expr(span);
        };
        rest.insert(0, x);
        self.intrinsic(op, rest, Ty::F64, span)
    }

    /// `String.fromCharCode(...)`, `String.fromCodePoint(...)`.
    fn string_static(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if !matches!(name, "fromCharCode" | "fromCodePoint") {
            self.error(
                codes::NO_PROPERTY,
                format!("`String` has no function `{name}`"),
                property.span,
            );
            return error_expr(span);
        }
        let op = if name == "fromCharCode" {
            Intrinsic::StrFromCharCode
        } else {
            Intrinsic::StrFromCodePoint
        };
        let mut parts = Vec::new();
        for a in args {
            let x = self.check_expr_coerce(ctx, a, Ty::F64);
            parts.push(self.intrinsic(op, vec![x], Ty::Str, span));
        }
        match parts.len() {
            0 => mk(ExprKind::Const(Const::Str(String::new())), Ty::Str, span),
            1 => parts.pop().expect("one part"),
            _ => mk(ExprKind::Concat(parts), Ty::Str, span),
        }
    }

    /// `console.log(a, b, ...)`: the values formatted and joined by spaces.
    fn console(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let op = match name {
            "log" | "info" | "debug" => Intrinsic::ConsoleLog,
            "error" | "warn" => Intrinsic::ConsoleError,
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`console` has no function `{name}`"),
                    property.span,
                );
                return error_expr(span);
            }
        };
        let mut parts = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if i > 0 {
                parts.push(mk(ExprKind::Const(Const::Str(" ".into())), Ty::Str, span));
            }
            let x = self.check_expr(ctx, a, None);
            if x.ty == Ty::Str || x.ty == Ty::Error {
                parts.push(x);
            } else if self.is_bigint(x.ty) {
                // `5n`
                parts.push(self.stringify(ctx, x));
                parts.push(mk(ExprKind::Const(Const::Str("n".into())), Ty::Str, span));
            } else {
                // Other values as Node shows them (`util.inspect`).
                let x = self.coerce(x, Ty::Any);
                parts.push(self.intrinsic(Intrinsic::Inspect, vec![x], Ty::Str, span));
            }
        }
        let text = match parts.len() {
            0 => mk(ExprKind::Const(Const::Str(String::new())), Ty::Str, span),
            1 => parts.pop().expect("one part"),
            _ => mk(ExprKind::Concat(parts), Ty::Str, span),
        };
        self.intrinsic(op, vec![text], Ty::Void, span)
    }

    /// Whether a value of type `from` can be coerced to `to` without error.
    fn can_coerce_to(&mut self, from: Ty, to: Ty) -> bool {
        if from == to || from == Ty::Never || to == Ty::Any || to == Ty::Unknown {
            return true;
        }
        let saved = std::mem::take(&mut self.diags);
        self.coerce(mk(ExprKind::Const(Const::Null), from, Span::default()), to);
        let ok = self.diags.is_empty();
        self.diags = saved;
        ok
    }

    /// `arr.concat(...items)` accepting both single `T` elements and `T[]`
    /// arrays (or `T | T[]` unions) in any mix.
    fn array_concat(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        elem: Ty,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let arr_ty = Ty::array(elem);
        let mut stmts = Vec::new();
        let mut others = Vec::with_capacity(args.len());
        for a in args {
            let expected = match &a.kind {
                ast::ExprKind::Array(_) => Some(arr_ty),
                _ => None,
            };
            let x = self.check_expr(ctx, a, expected);
            if x.ty == Ty::Error {
                return error_expr(span);
            }
            if self.can_coerce_to(x.ty, arr_ty) {
                others.push(self.coerce(x, arr_ty));
            } else if self.can_coerce_to(x.ty, elem) {
                let v = self.coerce(x, elem);
                others.push(mk(ExprKind::ArrayLit(vec![v]), arr_ty, a.span));
            } else if x.ty.is_union()
                && x.ty
                    .members()
                    .iter()
                    .all(|&m| self.can_coerce_to(m, arr_ty) || self.can_coerce_to(m, elem))
            {
                let tmp = self.temp(ctx, x, &mut stmts);
                let is_arr = mk(
                    ExprKind::TypeTest {
                        expr: Box::new(tmp.clone()),
                        test: hir::TypeTest::Array,
                    },
                    Ty::Bool,
                    a.span,
                );
                let then_e = self.narrow_checked(tmp.clone(), arr_ty);
                let else_e = mk(
                    ExprKind::ArrayLit(vec![self.narrow_checked(tmp, elem)]),
                    arr_ty,
                    a.span,
                );
                others.push(mk(
                    ExprKind::Cond {
                        cond: Box::new(is_arr),
                        then: Box::new(then_e),
                        else_: Box::new(else_e),
                    },
                    arr_ty,
                    a.span,
                ));
            } else {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("expected `{elem}` or `{arr_ty}`, found `{}`", x.ty),
                    a.span,
                );
                return error_expr(span);
            }
        }
        let rest = mk(ExprKind::ArrayLit(others), Ty::array(arr_ty), span);
        let call = self.call_prelude_static_hir(
            PreludeClass::Array,
            "concat",
            &[elem],
            vec![obj, rest],
            span,
        );
        if stmts.is_empty() {
            call
        } else {
            let ty = call.ty;
            mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(call),
                },
                ty,
                span,
            )
        }
    }

    /// `__jsonStringify(value, indent, allowlist?)` (the prelude's
    /// `JSON.stringify`).
    pub(crate) fn json_stringify(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if !(2..=3).contains(&args.len()) {
            self.error(
                codes::ARG_COUNT,
                "`__jsonStringify` takes 2 or 3 arguments",
                span,
            );
            return error_expr(span);
        }
        let v = self.check_expr(ctx, &args[0], None);
        let v = self.coerce(v, Ty::Any);
        let indent = self.check_expr(ctx, &args[1], None);
        let indent = self.coerce(indent, Ty::Any);
        let allowlist = match args.get(2) {
            Some(a) => {
                let x = self.check_expr(ctx, a, None);
                self.coerce(x, Ty::Any)
            }
            None => mk(ExprKind::Const(Const::Null), Ty::Any, span),
        };
        self.intrinsic(
            Intrinsic::JsonStringify,
            vec![v, indent, allowlist],
            Ty::Str,
            span,
        )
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

    /// `Object.keys` / `values` / `entries`.
    /// `Promise.all` / `allSettled` / `race` / `any` on an array literal
    /// whose elements have different types, or are not all promises (as
    /// in TypeScript, `Promise.all([p, q])` is a tuple `[A, B]`):
    ///
    /// - non-promise elements become `Promise.resolve(x)`;
    /// - `all`: `Promise.all([#q0.__settled(), ..]).then((_) => [#q0.value,
    ///   ..])`;
    /// - `allSettled`: the same over `__promise_outcome(#qi)`;
    /// - `race` / `any`: each promise mapped to `Promise<A | B>` first.
    fn promise_tuple(
        &mut self,
        ctx: &mut FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        let name = property.name.as_str();
        if id.name != "Promise" || !matches!(name, "all" | "allSettled" | "race" | "any") {
            return None;
        }
        let [arg] = args else {
            return None;
        };
        let ast::ExprKind::Array(elems) = &arg.kind else {
            return None;
        };
        if elems.is_empty()
            || elems
                .iter()
                .any(|e| matches!(e.kind, ast::ExprKind::Spread(_)))
        {
            return None;
        }
        // Already rewritten: promises in temporaries, all of one type.
        let temp =
            |e: &ast::Expr| matches!(&e.kind, ast::ExprKind::Ident(i) if i.name.starts_with('#'));
        if elems.iter().all(temp) {
            return None;
        }
        let mut stmts = Vec::new();
        let mut promises = Vec::new();
        let mut tys = Vec::new();
        for e in elems {
            let x = self.check_expr(ctx, e, None);
            if x.ty == Ty::Error {
                return Some(error_expr(span));
            }
            let espan = e.span;
            let p = match self.promise_elem(x.ty) {
                Some(t) => {
                    tys.push(t);
                    self.bind_temp(ctx, x, &mut stmts)
                }
                None => {
                    tys.push(x.ty);
                    let v = self.bind_temp(ctx, x, &mut stmts);
                    let call = method_call(name_expr("Promise", espan), "resolve", vec![v], espan);
                    let p = self.check_expr(ctx, &call, None);
                    self.bind_temp(ctx, p, &mut stmts)
                }
            };
            promises.push(p);
        }
        let same = tys.iter().all(|t| *t == tys[0]);
        let array = |items: Vec<ast::Expr>| ast::Expr {
            kind: ast::ExprKind::Array(items),
            span,
        };
        let combined = if same {
            // One element type: the array form.
            method_call(
                name_expr("Promise", span),
                name,
                vec![array(promises)],
                span,
            )
        } else if matches!(name, "race" | "any") {
            let u = Ty::union(tys.iter().copied());
            let widened = promises
                .into_iter()
                .map(|p| {
                    let lam = identity_lambda(u, span);
                    method_call(p, "then", vec![lam], span)
                })
                .collect();
            method_call(name_expr("Promise", span), name, vec![array(widened)], span)
        } else {
            let mut sources = promises;
            if name == "allSettled" {
                let mut outcomes = Vec::new();
                for p in sources {
                    let ph = self.check_expr(ctx, &p, None);
                    let elem = self.promise_elem(ph.ty).unwrap_or(Ty::Error);
                    let x = self.call_prelude_fn_hir(
                        crate::prelude::PreludeFn::PromiseOutcome,
                        &[elem],
                        vec![ph],
                        span,
                    );
                    outcomes.push(self.bind_temp(ctx, x, &mut stmts));
                }
                sources = outcomes;
            }
            // The element types of the result.
            let mut result = Vec::new();
            for p in &sources {
                let x = self.check_expr(ctx, p, None);
                result.push(self.promise_elem(x.ty).unwrap_or(Ty::Error));
            }
            let settled = sources
                .iter()
                .map(|p| method_call(p.clone(), "__settled", Vec::new(), span))
                .collect();
            let values = sources.iter().map(|p| member(p, "value", span)).collect();
            let lam = ast::Expr {
                kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
                    name: None,
                    params: vec![param("#settled", span)],
                    ret: Some(ast::TypeExpr::Internal(tuple_type(result).to_raw(), span)),
                    body: ast::LambdaBody::Expr(Box::new(array(values))),
                    is_arrow: true,
                    is_async: false,
                    is_generator: false,
                    span,
                })),
                span,
            };
            let joined = method_call(
                name_expr("Promise", span),
                "all",
                vec![array(settled)],
                span,
            );
            method_call(joined, "then", vec![lam], span)
        };
        let value = self.check_expr(ctx, &combined, None);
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

    /// `Object.assign(target, ...sources)`: with an object literal target,
    /// the object literal with the sources spread into it; otherwise the
    /// sources' fields assigned to the target one by one (statically known
    /// sources) or at run time (`any` and dictionaries).
    fn object_assign(&mut self, ctx: &mut FnCtx, args: &[ast::Expr], span: Span) -> hir::Expr {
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
                        (Some(t), None) if sty.is_dynamic() => ("assignToDict", Some(t)),
                        (Some(_), None) => {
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
                        (None, Some(t)) => ("assignFromDict", Some(t)),
                        (None, None) => ("assign", None),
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
                        self.coerce(x, Ty::Any)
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
            None => expected
                .and_then(|t| t.non_null().elem())
                .unwrap_or(Ty::Any),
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
                    Ty::Any => mk(ExprKind::Const(Const::Undefined), Ty::Any, span),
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

    /// `Object.is(a, b)`: SameValue equality (`NaN` equals `NaN`, `+0` !==
    /// `-0`).
    fn object_is(&mut self, ctx: &mut FnCtx, args: &[ast::Expr], span: Span) -> hir::Expr {
        let [a_expr, b_expr] = args else {
            self.error(codes::ARG_COUNT, "`Object.is` takes 2 arguments", span);
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        };
        let a = self.check_expr(ctx, a_expr, None);
        let b = self.check_expr(ctx, b_expr, None);
        if a.ty == Ty::Error || b.ty == Ty::Error {
            return error_expr(span);
        }
        if a.ty.is_numeric() && b.ty.is_numeric() {
            let mut stmts = Vec::new();
            let a = self.coerce(a, Ty::F64);
            let b = self.coerce(b, Ty::F64);
            let ta = self.bind_temp(ctx, a, &mut stmts);
            let tb = self.bind_temp(ctx, b, &mut stmts);
            let ex = |kind| ast::Expr { kind, span };
            let bin = |op, lhs, rhs| {
                ex(ast::ExprKind::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                })
            };
            let zero = ex(ast::ExprKind::Number {
                value: 0.0,
                is_int: false,
            });
            let one = ex(ast::ExprKind::Number {
                value: 1.0,
                is_int: false,
            });
            // `a === b ? (a !== 0 || 1 / a === 1 / b) : (a !== a && b !== b)`
            let cond = ex(ast::ExprKind::Cond {
                cond: Box::new(bin(ast::BinaryOp::Eq, ta.clone(), tb.clone())),
                then: Box::new(ex(ast::ExprKind::Logical {
                    op: ast::LogicalOp::Or,
                    lhs: Box::new(bin(ast::BinaryOp::Ne, ta.clone(), zero)),
                    rhs: Box::new(bin(
                        ast::BinaryOp::Eq,
                        bin(ast::BinaryOp::Div, one.clone(), ta.clone()),
                        bin(ast::BinaryOp::Div, one, tb.clone()),
                    )),
                })),
                else_: Box::new(ex(ast::ExprKind::Logical {
                    op: ast::LogicalOp::And,
                    lhs: Box::new(bin(ast::BinaryOp::Ne, ta.clone(), ta)),
                    rhs: Box::new(bin(ast::BinaryOp::Ne, tb.clone(), tb)),
                })),
            });
            let value = self.check_expr(ctx, &cond, None);
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                Ty::Bool,
                span,
            );
        }
        let eq = ast::Expr {
            kind: ast::ExprKind::Binary {
                op: ast::BinaryOp::Eq,
                lhs: Box::new(a_expr.clone()),
                rhs: Box::new(b_expr.clone()),
            },
            span,
        };
        self.check_expr(ctx, &eq, None)
    }

    /// `Object.hasOwn(obj, key)` -> `key in obj` (or
    /// `Object.keys(obj).includes(key)` for `any`).
    fn object_has_own(&mut self, ctx: &mut FnCtx, args: &[ast::Expr], span: Span) -> hir::Expr {
        let [obj_expr, key_expr] = args else {
            self.error(codes::ARG_COUNT, "`Object.hasOwn` takes 2 arguments", span);
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        };
        let obj = self.check_expr(ctx, obj_expr, None);
        let key = if obj.ty.dict_value().is_some() {
            self.check_dict_key(ctx, key_expr)
        } else {
            self.check_expr_coerce(ctx, key_expr, Ty::Str)
        };
        if obj.ty == Ty::Error || key.ty == Ty::Error {
            return error_expr(span);
        }
        if obj.ty.dict_value().is_some() {
            return mk(
                ExprKind::DictHas {
                    dict: Box::new(obj),
                    key: Box::new(key),
                },
                Ty::Bool,
                span,
            );
        }
        if obj.ty == Ty::Any {
            let keys = self.intrinsic(Intrinsic::AnyKeys, vec![obj], Ty::array(Ty::Str), span);
            return self.call_prelude_static_hir(
                PreludeClass::Array,
                "includes",
                &[Ty::Str],
                vec![keys, key],
                span,
            );
        }
        if let Some(fields) = self.fields_of(obj.ty) {
            if let ast::ExprKind::Str(k) = &key_expr.kind {
                let found = fields.iter().any(|(n, _)| n == k);
                return mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(obj)],
                        value: Box::new(mk(ExprKind::Const(Const::Bool(found)), Ty::Bool, span)),
                    },
                    Ty::Bool,
                    span,
                );
            }
            // Dynamic string key on static object: check against compile-time
            // key list.
            let key_lits: Vec<hir::Expr> = fields
                .into_iter()
                .map(|(n, _)| mk(ExprKind::Const(Const::Str(n)), Ty::Str, span))
                .collect();
            let arr = mk(ExprKind::ArrayLit(key_lits), Ty::array(Ty::Str), span);
            let inc = self.call_prelude_static_hir(
                PreludeClass::Array,
                "includes",
                &[Ty::Str],
                vec![arr, key],
                span,
            );
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(obj)],
                    value: Box::new(inc),
                },
                Ty::Bool,
                span,
            );
        }
        self.error(
            codes::TYPE_MISMATCH,
            format!("`Object.hasOwn` cannot inspect `{}`", obj.ty),
            obj_expr.span,
        );
        error_expr(span)
    }

    /// `Object.fromEntries(entries)` -> `Record<string, V>` (overloaded on
    /// `class __Object` for `[string, V][]` and `Map<string, V>`).
    fn object_from_entries(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        self.call_prelude_static_ast(
            ctx,
            crate::prelude::PreludeClass::Object,
            "fromEntries",
            &[],
            args,
            span,
        )
    }

    fn object_static(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if name == "assign" {
            return self.object_assign(ctx, args, span);
        }
        if name == "is" {
            return self.object_is(ctx, args, span);
        }
        if name == "hasOwn" {
            return self.object_has_own(ctx, args, span);
        }
        if name == "fromEntries" {
            return self.object_from_entries(ctx, args, span);
        }
        // `Object.freeze(x)` / `Object.isFrozen(x)`: objects are not
        // frozen (see the differences document).
        if let ("freeze" | "seal" | "preventExtensions", [arg]) = (name, args) {
            return self.check_expr(ctx, arg, None);
        }
        if !matches!(name, "keys" | "values" | "entries") {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("`Object.{name}` is not supported yet"),
                property.span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        }
        let [arg] = args else {
            self.error(
                codes::ARG_COUNT,
                format!("`Object.{name}` takes 1 argument"),
                span,
            );
            return error_expr(span);
        };
        let x = self.check_expr(ctx, arg, None);
        if x.ty == Ty::Error {
            return error_expr(span);
        }
        // Dictionaries: prelude functions.
        if name == "keys" && x.ty.dict_value().is_some() {
            return mk(ExprKind::DictKeys(Box::new(x)), Ty::array(Ty::Str), span);
        }
        if let Some(value_ty) = x.ty.dict_value() {
            return self.call_prelude_static_hir(
                crate::prelude::PreludeClass::Object,
                name,
                &[value_ty],
                vec![x],
                span,
            );
        }
        // Statically known objects: an array of their properties
        // (`[name, value]` pairs for `entries`).
        if name != "keys" && !x.ty.is_dynamic() {
            if let Some(fields) = self.fields_of(x.ty) {
                let fields: Vec<(String, Ty)> = fields
                    .into_iter()
                    .filter(|(n, _)| !crate::hidden_field(n))
                    .collect();
                let mut stmts = Vec::new();
                let recv = self.bind_temp(ctx, x, &mut stmts);
                let value_ty = if fields.is_empty() {
                    Ty::Never
                } else {
                    fields
                        .iter()
                        .map(|f| f.1)
                        .reduce(crate::typeops::common_type)
                        .expect("fields")
                };
                let ex = |kind| ast::Expr { kind, span };
                let items: Vec<ast::Expr> = fields
                    .iter()
                    .map(|(n, _)| {
                        let v = member(&recv, n, span);
                        if name == "values" {
                            v
                        } else {
                            ex(ast::ExprKind::Array(vec![
                                ex(ast::ExprKind::Str(n.clone())),
                                v,
                            ]))
                        }
                    })
                    .collect();
                let elem = if name == "values" {
                    value_ty
                } else {
                    crate::typeops::tuple_type(vec![Ty::Str, value_ty])
                };
                let value =
                    self.check_expr(ctx, &ex(ast::ExprKind::Array(items)), Some(Ty::array(elem)));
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
        if name != "keys" {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "`Object.{name}` is only supported on dictionaries (`Record<string, T>`), not `{}`",
                    x.ty
                ),
                span,
            );
            return error_expr(span);
        }
        // Statically known objects: their field names.
        let fields = if x.ty.is_dynamic() {
            None
        } else {
            self.fields_of(x.ty)
        };
        match fields {
            Some(fields) => {
                let names: Vec<hir::Expr> = fields
                    .into_iter()
                    .filter(|(n, _)| !crate::hidden_field(n))
                    .map(|(n, _)| mk(ExprKind::Const(Const::Str(n)), Ty::Str, span))
                    .collect();
                mk(
                    ExprKind::Seq {
                        stmts: vec![hir::Stmt::Expr(x)],
                        value: Box::new(mk(ExprKind::ArrayLit(names), Ty::array(Ty::Str), span)),
                    },
                    Ty::array(Ty::Str),
                    span,
                )
            }
            None => {
                let x = self.coerce(x, Ty::Any);
                self.intrinsic(Intrinsic::AnyKeys, vec![x], Ty::array(Ty::Str), span)
            }
        }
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

fn param(name: &str, span: Span) -> ast::Param {
    ast::Param {
        name: ast::Ident {
            name: name.into(),
            span,
        },
        ty: None,
        optional: false,
        default: None,
        rest: false,
        pattern: None,
        span,
    }
}

/// `(v) => v` returning `ty`.
fn identity_lambda(ty: Ty, span: Span) -> ast::Expr {
    ast::Expr {
        kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
            name: None,
            params: vec![param("#v", span)],
            ret: Some(ast::TypeExpr::Internal(ty.to_raw(), span)),
            body: ast::LambdaBody::Expr(Box::new(name_expr("#v", span))),
            is_arrow: true,
            is_async: false,
            is_generator: false,
            span,
        })),
        span,
    }
}
