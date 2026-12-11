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
use tsl_hir::{self as hir, ExprKind, Intrinsic, Ty};
use tsl_syntax::ast;

use crate::{
    destructure::{ident, name_expr},
    expr::error_expr,
    Binding, Checker, FnCtx,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn e(kind: ast::ExprKind, span: Span) -> ast::Expr {
    ast::Expr { kind, span }
}

fn method_call(object: ast::Expr, name: &str, args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Call {
            optional: false,
            callee: Box::new(e(
                ast::ExprKind::Member {
                    object: Box::new(object),
                    property: ident(name, span),
                    optional: false,
                },
                span,
            )),
            type_args: Vec::new(),
            args,
        },
        span,
    )
}

fn call(name: &str, args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::Call {
            optional: false,
            callee: Box::new(name_expr(name, span)),
            type_args: Vec::new(),
            args,
        },
        span,
    )
}

fn str_lit(s: &str, span: Span) -> ast::Expr {
    e(ast::ExprKind::Str(s.to_string()), span)
}

fn new_regexp(args: Vec<ast::Expr>, span: Span) -> ast::Expr {
    e(
        ast::ExprKind::New {
            class: ident("RegExp", span),
            type_args: Vec::new(),
            args,
        },
        span,
    )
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
        match self.module_get("RegExp") {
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
            _ => false,
        }
    }

    /// `m.index` / `m.input` / `m.groups` of a match array (`None` for
    /// other properties).
    pub(crate) fn match_info_read(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        property: &ast::Ident,
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let hir::TyKind::MatchArray(exec) = obj.ty.kind() else {
            return Err(obj);
        };
        if !matches!(property.name.as_str(), "index" | "input" | "groups") {
            return Err(obj);
        }
        let Some(Binding::Class(c)) = self.module_get("__MatchInfo") else {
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
        // `exec` results always have `index` and `input`.
        if exec && property.name != "groups" && field.ty.is_nullable() {
            let ty = field.ty.non_null();
            return Ok(self.narrow_checked(field, ty));
        }
        Ok(field)
    }

    /// The runtime functions the prelude calls (`None` for other names).
    pub(crate) fn regex_builtin(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> Option<hir::Expr> {
        use Intrinsic as I;
        let (op, params, ret) = match name {
            "__regexCompile" => (I::RegexCompile, vec![Ty::Str, Ty::Str], Ty::F64),
            "__regexExec" => (
                I::RegexExec,
                vec![Ty::F64, Ty::Str, Ty::F64],
                Ty::array(Ty::F64),
            ),
            "__regexNames" => (I::RegexNames, vec![Ty::F64], Ty::array(Ty::Str)),
            "__regexReplace" => (
                I::RegexReplace,
                vec![Ty::F64, Ty::Str, Ty::Str, Ty::F64],
                Ty::Str,
            ),
            "__toExecArray" | "__toMatchArray" => {
                let Some(Binding::Class(c)) = self.module_get("__MatchInfo") else {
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
                let ty = Ty::match_array(name == "__toExecArray");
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
        let recv = self.bind_temp(ctx, obj, &mut stmts);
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
        let pat = self.bind_temp(ctx, first, &mut stmts);
        let all = name == "replaceAll";
        let call = match name {
            // A regular expression literal (or `new RegExp(p, "...")`)
            // whose flags are known: `match` gives the matched strings
            // (`string[]`) with `g`, and an `exec` result without.
            "match" if is_re && literal_flags(&args[0]).is_some() => {
                let global = literal_flags(&args[0]).is_some_and(|f| f.contains('g'));
                if global {
                    method_call(pat, "__matchGlobal", vec![recv], span)
                } else {
                    method_call(pat, "exec", vec![recv], span)
                }
            }
            "match" | "search" | "matchAll" => {
                let re = if is_re {
                    pat
                } else if name == "matchAll" {
                    new_regexp(vec![pat, str_lit("g", span)], span)
                } else {
                    new_regexp(vec![pat], span)
                };
                method_call(re, &format!("__{name}"), vec![recv], span)
            }
            "split" if is_re => {
                let mut a = vec![recv];
                a.extend(args.iter().skip(1).cloned());
                method_call(pat, "__split", a, span)
            }
            "replace" | "replaceAll" if args.len() == 2 => {
                // The replacement: a function (by its parameter count) or a
                // string.
                let (rep, arity) = match &args[1].kind {
                    ast::ExprKind::Lambda(l) => {
                        let rest = l.params.last().is_some_and(|p| p.rest);
                        (
                            args[1].clone(),
                            Some(if rest { usize::MAX } else { l.params.len() }),
                        )
                    }
                    _ => {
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
                        (self.bind_temp(ctx, r, &mut stmts), arity)
                    }
                };
                match arity {
                    None if is_re => method_call(
                        pat,
                        "__replace",
                        vec![recv, rep, e(ast::ExprKind::Bool(all), span)],
                        span,
                    ),
                    None => {
                        return PatternCall::Plain {
                            obj: self.check_expr(ctx, &recv, None),
                            args: vec![pat, rep],
                            stmts,
                        }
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
                        let re = if is_re {
                            pat
                        } else {
                            let escaped = call("__regexEscape", vec![pat], span);
                            new_regexp(
                                vec![escaped, str_lit(if all { "g" } else { "" }, span)],
                                span,
                            )
                        };
                        call(
                            &format!("__strReplace{}", n.max(1)),
                            vec![recv, re, e(ast::ExprKind::Bool(all), span), rep],
                            span,
                        )
                    }
                }
            }
            _ => {
                let mut rest = vec![pat];
                rest.extend(args.iter().skip(1).cloned());
                return PatternCall::Plain {
                    obj: self.check_expr(ctx, &recv, None),
                    args: rest,
                    stmts,
                };
            }
        };
        let value = self.check_expr(ctx, &call, None);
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
