//! The standard library's built-in objects (S1): `Math` and `Number`.
//!
//! `Math.f(x)` becomes [`ExprKind::Math`] (a single instruction for
//! `sqrt`, `floor`, `ceil`, `trunc`, `abs`, `min` and `max` in native
//! code); the constants are compile-time constants. A local or module
//! declaration named `Math` / `Number` takes precedence.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Intrinsic, MathOp, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, Checker, FnCtx};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn num(x: f64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::F64(x)), Ty::F64, span)
}

impl Checker<'_> {
    /// The built-in object `object` names (`Math`, `Number`), unless a
    /// declaration shadows it.
    fn builtin_object<'e>(&self, ctx: &FnCtx, object: &'e ast::Expr) -> Option<&'e str> {
        let ast::ExprKind::Ident(id) = &object.kind else {
            return None;
        };
        let name = id.name.as_str();
        (matches!(
            name,
            "Math" | "Number" | "String" | "console" | "JSON" | "Object" | "performance"
        ) && self.lookup(ctx, name).is_none())
        .then_some(name)
    }

    /// `Math.PI`, `Number.MAX_SAFE_INTEGER`, ...
    pub(crate) fn std_member(
        &mut self,
        ctx: &FnCtx,
        object: &ast::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Option<hir::Expr> {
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
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        let obj = self.builtin_object(ctx, object)?;
        let name = property.name.as_str();
        match obj {
            "Number" if matches!(name, "parseInt" | "parseFloat") => {
                return Some(self.parse_number(ctx, name, args, span));
            }
            "Number" => return Some(self.number_call(ctx, name, property, args, span)),
            "String" => return Some(self.string_static(ctx, name, property, args, span)),
            "console" => return Some(self.console(ctx, name, property, args, span)),
            "JSON" => return Some(self.json(ctx, name, property, args, span)),
            "Object" => return Some(self.object_static(ctx, name, property, args, span)),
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

    fn intrinsic(&mut self, op: Intrinsic, args: Vec<hir::Expr>, ty: Ty, span: Span) -> hir::Expr {
        mk(ExprKind::Intrinsic { op, args }, ty, span)
    }

    /// An absent optional `number` argument (NaN) or string argument (0).
    fn absent(ty: Ty, span: Span) -> hir::Expr {
        if ty == Ty::Str {
            mk(ExprKind::Const(Const::Null), Ty::Null, span)
        } else {
            num(f64::NAN, span)
        }
    }

    /// Checks `args` against parameters of types `params` (the first
    /// `required` must be given); absent ones are filled in.
    fn builtin_args(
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
            return Ok(self.stringify(obj));
        }
        if let Some(elem) = obj.ty.elem() {
            // `xs.f(args)` is `__array_f(xs, args)` (prelude/array.ts);
            // `reduce` without an initial value is `__array_reduce1`.
            let f = match name {
                "reduce" | "reduceRight" if args.len() == 1 => format!("__array_{name}1"),
                "sort" if args.is_empty() => "__array_sort0".to_string(),
                "flat" if elem.elem().is_none() => return Err(obj),
                _ => format!("__array_{name}"),
            };
            if !matches!(self.module_scope.get(&f), Some(crate::Binding::Func(_))) {
                return Err(obj);
            }
            let mut stmts = Vec::new();
            let recv = self.bind_temp(ctx, obj, &mut stmts);
            let mut all = vec![recv];
            all.extend(args.iter().cloned());
            let call = ast::Expr {
                kind: ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(ast::Expr {
                        kind: ast::ExprKind::Ident(ast::Ident {
                            name: f,
                            span: method.span,
                        }),
                        span: method.span,
                    }),
                    type_args: Vec::new(),
                    args: all,
                },
                span,
            };
            let value = self.check_expr(ctx, &call, None);
            let ty = value.ty;
            return Ok(mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                ty,
                span,
            ));
        }
        if obj.ty != Ty::Str {
            return Err(obj);
        }
        use Intrinsic as I;
        let nullable_str = Ty::union([Ty::Str, Ty::Null]);
        let (op, params, required, ret): (Intrinsic, &[Ty], usize, Ty) = match name {
            "toString" | "valueOf" if args.is_empty() => return Ok(obj),
            "concat" => {
                let mut parts = vec![obj];
                for a in args {
                    let x = self.check_expr(ctx, a, None);
                    parts.push(self.stringify(x));
                }
                return Ok(mk(ExprKind::Concat(parts), Ty::Str, span));
            }
            "charAt" => (I::StrCharAt, &[n], 0, s),
            "charCodeAt" => (I::StrCharCodeAt, &[n], 0, n),
            "codePointAt" => (I::StrCodePointAt, &[n], 1, n),
            "at" => (I::StrAt, &[n], 1, nullable_str),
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
        Ok(self.intrinsic(op, rest, ret, span))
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
        let x = self.stringify(x);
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
        let mut parts = Vec::new();
        for a in args {
            let x = self.check_expr_coerce(ctx, a, Ty::F64);
            parts.push(self.intrinsic(Intrinsic::StrFromCode, vec![x], Ty::Str, span));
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
            let stringifiable = x.ty == Ty::Str
                || x.ty.is_numeric()
                || x.ty == Ty::Bool
                || x.ty.is_union()
                || x.ty == Ty::Null
                || x.ty.is_dynamic()
                || x.ty == Ty::Error;
            let x = if stringifiable || self.is_bigint(x.ty) {
                x
            } else {
                // Objects, arrays and functions are shown as `any` values.
                self.coerce(x, Ty::Any)
            };
            parts.push(self.stringify(x));
        }
        let text = match parts.len() {
            0 => mk(ExprKind::Const(Const::Str(String::new())), Ty::Str, span),
            1 => parts.pop().expect("one part"),
            _ => mk(ExprKind::Concat(parts), Ty::Str, span),
        };
        self.intrinsic(op, vec![text], Ty::Void, span)
    }

    /// `JSON.stringify(value, null, indent)` / `JSON.parse(text)`.
    fn json(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        match name {
            "stringify" => {
                if args.is_empty() || args.len() > 3 {
                    self.error(
                        codes::ARG_COUNT,
                        "`JSON.stringify` takes 1 to 3 arguments",
                        span,
                    );
                    return error_expr(span);
                }
                if let Some(r) = args.get(1) {
                    if !matches!(r.kind, ast::ExprKind::Null) {
                        self.error(
                            codes::NOT_IMPLEMENTED,
                            "a replacer for `JSON.stringify` is not supported yet; pass `null`",
                            r.span,
                        );
                    }
                }
                let v = self.check_expr(ctx, &args[0], None);
                let v = self.coerce(v, Ty::Any);
                let indent = match args.get(2) {
                    Some(a) => {
                        let x = self.check_expr(ctx, a, None);
                        self.coerce(x, Ty::Any)
                    }
                    None => mk(ExprKind::Const(Const::Null), Ty::Null, span),
                };
                self.intrinsic(Intrinsic::JsonStringify, vec![v, indent], Ty::Str, span)
            }
            "parse" => {
                let Some(Some(args)) = self
                    .builtin_args(
                        ctx,
                        "JSON.parse",
                        &[Ty::Str],
                        1,
                        &args[..args.len().min(1)],
                        span,
                    )
                    .map(Some)
                else {
                    return error_expr(span);
                };
                self.intrinsic(Intrinsic::JsonParse, args, Ty::Any, span)
            }
            _ => {
                self.error(
                    codes::NO_PROPERTY,
                    format!("`JSON` has no function `{name}`"),
                    property.span,
                );
                error_expr(span)
            }
        }
    }

    /// `Object.keys` / `values` / `entries`.
    fn object_static(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        property: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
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
            let mut stmts = Vec::new();
            let recv = self.bind_temp(ctx, x, &mut stmts);
            let call = ast::Expr {
                kind: ast::ExprKind::Call {
                    optional: false,
                    callee: Box::new(ast::Expr {
                        kind: ast::ExprKind::Ident(ast::Ident {
                            name: format!("__object_{name}"),
                            span,
                        }),
                        span,
                    }),
                    type_args: vec![ast::TypeExpr::Internal(value_ty.to_raw(), span)],
                    args: vec![recv],
                },
                span,
            };
            let value = self.check_expr(ctx, &call, None);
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
                    .filter(|(n, _)| !n.starts_with('#') && !n.ends_with("#fn"))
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
