//! Regular expressions in the checker (C6b).
//!
//! `RegExp` is a prelude class (`prelude/regexp.ts`). This module adds what
//! the class cannot express by itself:
//!
//! - the match result types `RegExpMatchArray` / `RegExpExecArray`
//!   (`TyKind::MatchArray`): arrays of `string | undefined` whose `index`,
//!   `input` and `groups` are read from the `__MatchInfo` in the array's extra
//!   reference;
//! - the string methods taking a pattern (`match`, `matchAll`, `search`,
//!   `replace`, `replaceAll`, `split`), rewritten to methods of the `RegExp` (a
//!   string pattern of `match` / `matchAll` / `search` is a regular expression,
//!   as in JavaScript; `replace` with a function uses the escaped string);
//! - the runtime functions the prelude calls (`__regexCompile`, ...).

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, Intrinsic, Ty};
use tsl_syntax::ast;

use crate::{
    expr::error_expr,
    prelude::{IntrinsicFn, PreludeClass},
    Binding, Checker, FnCtx,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// The flags of a regular expression literal (lowered to
/// `new RegExp("p", "f")`) or of `new RegExp(p, "f")` / `new RegExp(p)`.
fn literal_flags(e: &ast::Expr) -> Option<&str> {
    let ast::ExprKind::New { class, args, .. } = &e.kind else {
        return None;
    };
    if class.name != "RegExp" {
        return None;
    }
    match args.as_slice() {
        [_, f] => match &f.kind {
            ast::ExprKind::Str(s) => Some(s),
            _ => None,
        },
        [_] => Some(""),
        _ => None,
    }
}

/// What a string method's pattern-related call becomes.
pub(crate) enum PatternCall {
    /// Fully handled.
    Done(hir::Expr),
    /// A string pattern with a string replacement: the receiver and the
    /// arguments (bound to temporaries by `stmts`) for the runtime string
    /// functions.
    Plain {
        obj: hir::Expr,
        args: Vec<ast::Expr>,
        stmts: Vec<hir::Stmt>,
    },
}

impl Checker<'_> {
    /// The prelude class `RegExp` (when the program uses it).
    pub(crate) fn regexp_class(&self) -> Option<usize> {
        match self.prelude_get("RegExp") {
            Some(Binding::Class(c)) if self.classes[c].name == "RegExp" => Some(c),
            _ => None,
        }
    }

    fn is_regexp(&self, t: Ty) -> bool {
        self.regexp_class().is_some_and(|c| self.classes[c].ty == t)
    }

    /// Whether `from` is a match array type that is a `to` (an array of
    /// its elements, or `RegExpMatchArray` for `RegExpExecArray`).
    pub(crate) fn match_array_upcast(from: Ty, to: Ty) -> bool {
        match from.kind() {
            hir::TyKind::MatchArray(exec) => {
                from.elem().is_some_and(|el| to == Ty::array(el))
                    || (exec && to == Ty::match_array(false))
            }
            hir::TyKind::MatchIndices(el) => to == Ty::array(el),
            _ => false,
        }
    }

    /// `m.index` / `m.input` / `m.groups` / `m.indices` of a match array, or
    /// `m.indices.groups` of a `RegExpIndicesArray` (`Err` for other
    /// properties).
    pub(crate) fn match_info_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        if let hir::TyKind::MatchIndices(_) = obj.ty.kind() {
            if property.name == "groups" {
                let pair = crate::typeops::tuple_type(vec![Ty::F64, Ty::F64]);
                let entry = Ty::union([pair, Ty::Undefined]);
                let ty = Ty::union([Ty::dict(entry), Ty::Undefined]);
                return Ok(mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::ArrayExtra,
                        args: vec![obj],
                    },
                    ty,
                    span,
                ));
            }
            return Err(obj);
        }
        let hir::TyKind::MatchArray(exec) = obj.ty.kind() else {
            return Err(obj);
        };
        if !matches!(
            property.name.as_str(),
            "index" | "input" | "groups" | "indices"
        ) {
            return Err(obj);
        }
        let Some(Binding::Class(c)) = self.prelude_get("__MatchInfo") else {
            return Err(obj);
        };
        // Every match array the prelude makes has its `__MatchInfo`.
        let info = mk(
            ExprKind::Intrinsic {
                op: Intrinsic::ArrayExtra,
                args: vec![obj],
            },
            self.classes[c].ty,
            span,
        );
        let field = self.field_read(ctx, info, c, property, span);
        // `__MatchInfo.index` is stored unboxed (`-1` when absent in global
        // `match()`).
        if !exec && property.name == "index" && field.ty == Ty::F64 {
            let mut stmts = Vec::new();
            let idx = self.temp(ctx, field, &mut stmts);
            let cond = mk(
                ExprKind::Compare {
                    op: hir::CmpOp::Lt,
                    lhs: Box::new(idx.clone()),
                    rhs: Box::new(mk(ExprKind::Const(hir::Const::F64(0.0)), Ty::F64, span)),
                },
                Ty::Bool,
                span,
            );
            let ty = Ty::union([Ty::F64, Ty::Undefined]);
            let undef = mk(ExprKind::Const(hir::Const::Undefined), Ty::Undefined, span);
            let val = mk(
                ExprKind::Cond {
                    cond: Box::new(cond),
                    then: Box::new(undef),
                    else_: Box::new(self.coerce(idx, ty)),
                },
                ty,
                span,
            );
            return Ok(mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(val),
                },
                ty,
                span,
            ));
        }
        // `exec` results always have `index` and `input`.
        if exec && !matches!(property.name.as_str(), "groups" | "indices") && field.ty.is_nullable()
        {
            let ty = field.ty.non_null();
            return Ok(self.narrow_checked(field, ty));
        }
        Ok(field)
    }

    /// The runtime functions the prelude calls (`None` for other names).
    pub(crate) fn regex_builtin(
        &mut self,
        ctx: &mut FnCtx,
        which: IntrinsicFn,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        use Intrinsic as I;
        let (name, op, params, ret) = match which {
            IntrinsicFn::RegexCompile => (
                "__regexCompile",
                I::RegexCompile,
                vec![Ty::Str, Ty::Str],
                Ty::F64,
            ),
            IntrinsicFn::RegexExec => (
                "__regexExec",
                I::RegexExec,
                vec![Ty::F64, Ty::Str, Ty::F64],
                Ty::array(Ty::F64),
            ),
            IntrinsicFn::RegexExecParts => (
                "__regexExecParts",
                I::RegexExecParts,
                vec![Ty::F64, Ty::Str, Ty::F64, Ty::Bool, Ty::array(Ty::I32)],
                Ty::union([Ty::array(Ty::union([Ty::Str, Ty::Undefined])), Ty::Null]),
            ),
            IntrinsicFn::RegexNames => (
                "__regexNames",
                I::RegexNames,
                vec![Ty::F64],
                Ty::array(Ty::Str),
            ),
            IntrinsicFn::RegexReplace => (
                "__regexReplace",
                I::RegexReplace,
                vec![Ty::F64, Ty::Str, Ty::Str, Ty::F64],
                Ty::Str,
            ),
            IntrinsicFn::ToExecArray | IntrinsicFn::ToMatchArray => {
                let name = if which == IntrinsicFn::ToExecArray {
                    "__toExecArray"
                } else {
                    "__toMatchArray"
                };
                let Some(Binding::Class(c)) = self.prelude_get("__MatchInfo") else {
                    return None;
                };
                let elems = Ty::array(Ty::union([Ty::Str, Ty::Undefined]));
                let info = self.classes[c].ty;
                let checked = self.builtin_args(ctx, name, &[elems, info], 2, args, span)?;
                let [arr, info]: [hir::Expr; 2] = checked.try_into().ok()?;
                let mut stmts = Vec::new();
                let a = self.temp(ctx, arr, &mut stmts);
                stmts.push(hir::Stmt::Expr(self.intrinsic(
                    I::ArraySetExtra,
                    vec![a.clone(), info],
                    Ty::F64,
                    span,
                )));
                let ty = Ty::match_array(which == IntrinsicFn::ToExecArray);
                let mut value = a;
                value.ty = ty;
                return Some(mk(
                    ExprKind::Seq {
                        stmts,
                        value: Box::new(value),
                    },
                    ty,
                    span,
                ));
            }
            IntrinsicFn::ToIndicesArray => {
                let pair = crate::typeops::tuple_type(vec![Ty::F64, Ty::F64]);
                let entry = Ty::union([pair, Ty::Undefined]);
                let elems = Ty::array(entry);
                let groups_ty = Ty::union([Ty::dict(entry), Ty::Undefined]);
                let checked =
                    self.builtin_args(ctx, "__toIndicesArray", &[elems, groups_ty], 2, args, span)?;
                let [arr, groups]: [hir::Expr; 2] = checked.try_into().ok()?;
                let mut stmts = Vec::new();
                let a = self.temp(ctx, arr, &mut stmts);
                stmts.push(hir::Stmt::Expr(self.intrinsic(
                    I::ArraySetExtra,
                    vec![a.clone(), groups],
                    Ty::F64,
                    span,
                )));
                let ty = Ty::match_indices(entry);
                let mut value = a;
                value.ty = ty;
                return Some(mk(
                    ExprKind::Seq {
                        stmts,
                        value: Box::new(value),
                    },
                    ty,
                    span,
                ));
            }
            _ => return None,
        };
        let n = params.len();
        let checked = self.builtin_args(ctx, name, &params, n, args, span)?;
        Some(self.intrinsic(op, checked, ret, span))
    }

    /// `s.match(p)`, `s.matchAll(p)`, `s.search(p)`, `s.replace(p, r)`,
    /// `s.replaceAll(p, r)`, `s.split(p, limit)` with a pattern that is not
    /// a string literal (or a replacement function).
    pub(crate) fn string_pattern_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> PatternCall {
        let mut stmts = Vec::new();
        let recv_hir = self.temp(ctx, obj, &mut stmts);
        let first = self.check_expr(ctx, &args[0], None);
        if first.ty == Ty::Error {
            return PatternCall::Done(error_expr(span));
        }
        let is_re = self.is_regexp(first.ty);
        if !is_re && first.ty != Ty::Str {
            self.error(
                codes::TYPE_MISMATCH,
                format!(
                    "`{name}` takes a string or a `RegExp`, found `{}`",
                    first.ty
                ),
                args[0].span,
            );
            return PatternCall::Done(error_expr(span));
        }
        if !is_re
            && self.regexp_class().is_none()
            && matches!(name, "match" | "matchAll" | "search")
        {
            // The prelude part is only parsed for programs that mention
            // `RegExp` or use a regular expression literal.
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "`{name}` with a string pattern needs `RegExp`: write `new RegExp(pattern)`"
                ),
                span,
            );
            return PatternCall::Done(error_expr(span));
        }
        let all = name == "replaceAll";
        let value = match name {
            // A regular expression literal (or `new RegExp(p, "...")`)
            // whose flags are known: `match` gives the matched strings
            // (`string[]`) with `g`, and an `exec` result without.
            "match" if is_re && literal_flags(&args[0]).is_some() => {
                let global = literal_flags(&args[0]).is_some_and(|f| f.contains('g'));
                let m = if global { "__matchGlobal" } else { "exec" };
                self.call_prelude_method_hir(PreludeClass::RegExp, first, m, vec![recv_hir], span)
            }
            "match" | "search" | "matchAll" => {
                let re = if is_re {
                    first
                } else if name == "matchAll" {
                    let g = mk(ExprKind::Const(Const::Str("g".into())), Ty::Str, span);
                    self.new_prelude_class_hir(PreludeClass::RegExp, vec![first, g], span)
                } else {
                    self.new_prelude_class_hir(PreludeClass::RegExp, vec![first], span)
                };
                self.call_prelude_method_hir(
                    PreludeClass::RegExp,
                    re,
                    &format!("__{name}"),
                    vec![recv_hir],
                    span,
                )
            }
            "split" if is_re => {
                let mut call_args = vec![recv_hir];
                for a in args.iter().skip(1) {
                    call_args.push(self.check_expr(ctx, a, None));
                }
                self.call_prelude_method_hir(
                    PreludeClass::RegExp,
                    first,
                    "__split",
                    call_args,
                    span,
                )
            }
            "replace" | "replaceAll" if args.len() == 2 => {
                // Determine whether `args[1]` is a string or a replacement
                // callback (and its parameter count).
                let is_lambda = matches!(&args[1].kind, ast::ExprKind::Lambda(_));
                let (rep_hir, arity) = if let ast::ExprKind::Lambda(l) = &args[1].kind {
                    let rest = l.params.last().is_some_and(|p| p.rest);
                    (None, Some(if rest { usize::MAX } else { l.params.len() }))
                } else {
                    let r = self.check_expr(ctx, &args[1], None);
                    if r.ty == Ty::Error {
                        return PatternCall::Done(error_expr(span));
                    }
                    let arity = r.ty.signature().map(|(p, _)| p.len());
                    if arity.is_none() && r.ty != Ty::Str {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "the replacement must be a string or a function, found `{}`",
                                r.ty
                            ),
                            args[1].span,
                        );
                        return PatternCall::Done(error_expr(span));
                    }
                    (Some(r), arity)
                };
                match arity {
                    None if is_re => {
                        let rep = rep_hir.expect("checked string replacement");
                        let all_hir = mk(ExprKind::Const(Const::Bool(all)), Ty::Bool, span);
                        self.call_prelude_method_hir(
                            PreludeClass::RegExp,
                            first,
                            "__replace",
                            vec![recv_hir, rep, all_hir],
                            span,
                        )
                    }
                    None => {
                        let pat = self.bind_temp(ctx, first, &mut stmts);
                        let rep = self.bind_temp(
                            ctx,
                            rep_hir.expect("checked string replacement"),
                            &mut stmts,
                        );
                        return PatternCall::Plain {
                            obj: recv_hir,
                            args: vec![pat, rep],
                            stmts,
                        };
                    }
                    Some(n) => {
                        if n > 6 {
                            self.error(
                                codes::NOT_IMPLEMENTED,
                                "a replacement function with more than 6 parameters (or a rest parameter) is not supported",
                                args[1].span,
                            );
                            return PatternCall::Done(error_expr(span));
                        }
                        let helper_name = format!("__strReplace{}", n.max(1));
                        let rep = if is_lambda {
                            let expected_cb = self
                                .prelude_static_func(PreludeClass::RegExp, &helper_name)
                                .and_then(|f| self.funcs[f.0 as usize].params.get(3).copied());
                            self.check_expr(ctx, &args[1], expected_cb)
                        } else {
                            rep_hir.expect("checked callback")
                        };
                        let re = if is_re {
                            first
                        } else {
                            let escaped = self.call_prelude_static_hir(
                                PreludeClass::RegExp,
                                "__escape",
                                &[],
                                vec![first],
                                span,
                            );
                            let flags = mk(
                                ExprKind::Const(Const::Str(if all { "g" } else { "" }.into())),
                                Ty::Str,
                                span,
                            );
                            self.new_prelude_class_hir(
                                PreludeClass::RegExp,
                                vec![escaped, flags],
                                span,
                            )
                        };
                        let all_hir = mk(ExprKind::Const(Const::Bool(all)), Ty::Bool, span);
                        self.call_prelude_static_hir(
                            PreludeClass::RegExp,
                            &helper_name,
                            &[],
                            vec![recv_hir, re, all_hir, rep],
                            span,
                        )
                    }
                }
            }
            _ => {
                let pat = self.bind_temp(ctx, first, &mut stmts);
                let mut rest = vec![pat];
                rest.extend(args.iter().skip(1).cloned());
                return PatternCall::Plain {
                    obj: recv_hir,
                    args: rest,
                    stmts,
                };
            }
        };
        let ty = value.ty;
        PatternCall::Done(mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(value),
            },
            ty,
            span,
        ))
    }
}
