//! Centralized compiler-to-prelude HIR calls and atomic compiler intrinsics.
//!
//! Instead of synthesizing `ast::ExprKind::Call` nodes with magic `"__*"`
//! strings during type checking, built-in operations invoke prelude classes
//! (`__Array`, `__Object`, `__symbol`, `RegExp`) and helpers directly at the
//! HIR level.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, FuncId, Intrinsic, Ty};
use tsl_syntax::ast;

use crate::{
    class::StaticMember,
    expr::{error_expr, mk},
    generics::GenericSig,
    Binding, Checker, FnCtx,
};

/// Built-in prelude classes whose static/instance methods are invoked by the
/// checker at the HIR level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreludeClass {
    Array,
    Object,
    Symbol,
    BigInt,
    RegExp,
    Json,
}

impl PreludeClass {
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::Array => "__Array",
            Self::Object => "__Object",
            Self::Symbol => "__symbol",
            Self::BigInt => "__bigint",
            Self::RegExp => "RegExp",
            Self::Json => "JSON",
        }
    }
}

/// Atomic compiler intrinsics invoked from prelude code (`__jsonParse`,
/// `__hash`, `__dateNow`, `__regexCompile`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntrinsicFn {
    JsonParse,
    JsonStringify,
    Hash,
    DateNow,
    PerfNow,
    RegexCompile,
    RegexExec,
    RegexExecParts,
    RegexNames,
    RegexReplace,
    ToExecArray,
    ToMatchArray,
    ToIndicesArray,
    ArrayReserve,
    WeakRefNew,
    WeakRefDeref,
    EphemeronNew,
    EphemeronKey,
    EphemeronVal,
    EphemeronSetVal,
}

impl IntrinsicFn {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "__jsonParse" => Some(Self::JsonParse),
            "__jsonStringify" => Some(Self::JsonStringify),
            "__hash" => Some(Self::Hash),
            "__dateNow" => Some(Self::DateNow),
            "__perfNow" => Some(Self::PerfNow),
            "__regexCompile" => Some(Self::RegexCompile),
            "__regexExec" => Some(Self::RegexExec),
            "__regexExecParts" => Some(Self::RegexExecParts),
            "__regexNames" => Some(Self::RegexNames),
            "__regexReplace" => Some(Self::RegexReplace),
            "__toExecArray" => Some(Self::ToExecArray),
            "__toMatchArray" => Some(Self::ToMatchArray),
            "__toIndicesArray" => Some(Self::ToIndicesArray),
            "__arrayReserve" => Some(Self::ArrayReserve),
            "__weakRefNew" => Some(Self::WeakRefNew),
            "__weakRefDeref" => Some(Self::WeakRefDeref),
            "__ephemeronNew" => Some(Self::EphemeronNew),
            "__ephemeronKey" => Some(Self::EphemeronKey),
            "__ephemeronVal" => Some(Self::EphemeronVal),
            "__ephemeronSetVal" => Some(Self::EphemeronSetVal),
            _ => None,
        }
    }

    pub(crate) fn accepts_type_args(self) -> bool {
        matches!(
            self,
            Self::JsonParse | Self::WeakRefDeref | Self::EphemeronKey | Self::EphemeronVal
        )
    }
}

/// Internal top-level prelude functions still called directly by compiler
/// lowerings (never via synthetic AST).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreludeFn {
    ToNumber,
    PromiseOutcome,
}

impl PreludeFn {
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::ToNumber => "__toNumber",
            Self::PromiseOutcome => "__promise_outcome",
        }
    }
}

impl Checker<'_> {
    /// Looks up a prelude class and ensures it is resolved.
    pub(crate) fn prelude_class(&mut self, which: PreludeClass) -> Option<usize> {
        let Binding::Class(c) = self.module_scope.get(which.symbol()).copied()? else {
            return None;
        };
        self.resolve_class(c);
        Some(c)
    }

    /// Looks up a non-generic static method `FuncId` on a prelude class.
    pub(crate) fn prelude_static_func(
        &mut self,
        which: PreludeClass,
        method_name: &str,
    ) -> Option<FuncId> {
        let class = self.prelude_class(which)?;
        match self.classes[class].statics.get(method_name).copied() {
            Some(StaticMember::Method { func, .. }) => Some(func),
            _ => None,
        }
    }

    /// Constructs a prelude class instance directly in HIR (coercing arguments
    /// and filling trailing nullable parameters with `undefined`).
    pub(crate) fn new_prelude_class_hir(
        &mut self,
        which: PreludeClass,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let Some(class) = self.prelude_class(which) else {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("prelude class `{}` is not available", which.symbol()),
                span,
            );
            return error_expr(span);
        };
        let ctor = self.classes[class].ctor;
        let params = self.funcs[ctor.0 as usize].params.clone();
        let mut out: Vec<hir::Expr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| match params.get(i) {
                Some(&p) => self.coerce(a, p),
                None => a,
            })
            .collect();
        for &p in params.iter().skip(out.len()) {
            out.push(mk(ExprKind::Const(Const::Undefined), p, span));
        }
        mk(
            ExprKind::New {
                class: hir::ClassId(class as u32),
                ctor,
                args: out,
            },
            self.classes[class].ty,
            span,
        )
    }

    /// Calls a non-generic instance method on a prelude class directly in HIR.
    pub(crate) fn call_prelude_method_hir(
        &mut self,
        which: PreludeClass,
        obj: hir::Expr,
        method_name: &str,
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let Some(class) = self.prelude_class(which) else {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("prelude class `{}` is not available", which.symbol()),
                span,
            );
            return error_expr(span);
        };
        let Some(m) = self.classes[class].method(method_name).cloned() else {
            self.error(
                codes::NO_PROPERTY,
                format!(
                    "prelude class `{}` has no method `{method_name}`",
                    which.symbol()
                ),
                span,
            );
            return error_expr(span);
        };
        let ret = self.method_ret(m.func, span);
        let params = self.funcs[m.func.0 as usize].params.clone();
        let mut all = vec![obj];
        for (i, a) in args.into_iter().enumerate() {
            all.push(match params.get(i) {
                Some(&p) => self.coerce(a, p),
                None => a,
            });
        }
        for &p in params.iter().skip(all.len() - 1) {
            all.push(mk(ExprKind::Const(Const::Undefined), p, span));
        }
        mk(
            ExprKind::Call {
                func: m.func,
                args: all,
            },
            ret,
            span,
        )
    }

    /// Calls a static method on a prelude class with AST arguments (supports
    /// overloads and generic type inference).
    pub(crate) fn call_prelude_static_ast(
        &mut self,
        ctx: &mut FnCtx,
        which: PreludeClass,
        method_name: &str,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let Some(class) = self.prelude_class(which) else {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("prelude class `{}` is not available", which.symbol()),
                span,
            );
            return error_expr(span);
        };
        let ident = ast::Ident {
            name: method_name.into(),
            span,
        };
        self.static_call(ctx, class, &ident, type_args, args, span)
    }

    /// Calls a static method on a prelude class with already-checked HIR
    /// arguments and explicit concrete type arguments (zero AST synthesis).
    pub(crate) fn call_prelude_static_hir(
        &mut self,
        which: PreludeClass,
        method_name: &str,
        type_args: &[Ty],
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let Some(class) = self.prelude_class(which) else {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("prelude class `{}` is not available", which.symbol()),
                span,
            );
            return error_expr(span);
        };
        let func = if let Some(g) = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == method_name && g.is_static)
            .cloned()
        {
            let Some(f) = self.instantiate_method(g.owner, g.mi, type_args.to_vec(), span) else {
                return error_expr(span);
            };
            f
        } else if let Some(StaticMember::Method { func, .. }) =
            self.classes[class].statics.get(method_name).copied()
        {
            func
        } else {
            self.error(
                codes::NO_PROPERTY,
                format!(
                    "prelude class `{}` has no static method `{method_name}`",
                    which.symbol()
                ),
                span,
            );
            return error_expr(span);
        };
        let ret = self.method_ret(func, span);
        let params = self.funcs[func.0 as usize].params.clone();
        let mut coerced: Vec<hir::Expr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| match params.get(i) {
                Some(&p) => self.coerce(a, p),
                None => a,
            })
            .collect();
        for &p in params.iter().skip(coerced.len()) {
            coerced.push(mk(ExprKind::Const(Const::Undefined), p, span));
        }
        mk(
            ExprKind::Call {
                func,
                args: coerced,
            },
            ret,
            span,
        )
    }

    /// Calls a static method on a prelude class where parameter 0 has already
    /// been checked to `first` (e.g., an array receiver `xs: T[]` or array-like
    /// `{ length: number }`) and `rest` are the remaining AST arguments.
    ///
    /// Returns `Err(first)` when the prelude class has no such static method.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call_prelude_static_with_first(
        &mut self,
        ctx: &mut FnCtx,
        which: PreludeClass,
        method_name: &str,
        display_name: &str,
        first: hir::Expr,
        type_args: &[ast::TypeExpr],
        rest: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let Some(class) = self.prelude_class(which) else {
            return Err(first);
        };
        if let Some(g) = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == method_name && g.is_static)
            .cloned()
        {
            let decl = self.class_decl(g.owner).clone();
            let m = &decl.methods[g.mi];
            let sig = GenericSig {
                name: display_name,
                type_params: &m.type_params,
                params: &m.params,
                ret: m.ret.as_ref(),
                outer: self.classes[g.owner].type_args.clone(),
            };
            let Some((tys, checked_rest)) =
                self.infer_call_with_first(ctx, &sig, first.ty, type_args, rest, span)
            else {
                return Ok(error_expr(span));
            };
            if tys.contains(&Ty::Error) {
                return Ok(error_expr(span));
            }
            let Some(func) = self.instantiate_method(g.owner, g.mi, tys, span) else {
                return Ok(error_expr(span));
            };
            let ret = self.method_ret(func, span);
            let (callee, all) = self.finish_call_with_first(
                ctx,
                display_name,
                func,
                first,
                rest,
                checked_rest,
                span,
            );
            return Ok(mk(
                ExprKind::Call {
                    func: callee,
                    args: all,
                },
                ret,
                span,
            ));
        }
        if let Some(StaticMember::Method { func, .. }) =
            self.classes[class].statics.get(method_name).copied()
        {
            let ret = self.method_ret(func, span);
            let (callee, all) =
                self.finish_call_with_first(ctx, display_name, func, first, rest, Vec::new(), span);
            return Ok(mk(
                ExprKind::Call {
                    func: callee,
                    args: all,
                },
                ret,
                span,
            ));
        }
        Err(first)
    }

    /// Calls a top-level internal prelude function with already-checked HIR
    /// arguments and explicit concrete type arguments (zero AST synthesis).
    pub(crate) fn call_prelude_fn_hir(
        &mut self,
        which: PreludeFn,
        type_args: &[Ty],
        args: Vec<hir::Expr>,
        span: Span,
    ) -> hir::Expr {
        let name = which.symbol();
        let Some(Binding::Func(id)) = self.module_scope.get(name).copied() else {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("prelude function `{name}` is not available"),
                span,
            );
            return error_expr(span);
        };
        let func = if !self.funcs[id.0 as usize].type_params.is_empty() {
            let Some(f) = self.instantiate_fn(id, type_args.to_vec(), span) else {
                return error_expr(span);
            };
            f
        } else {
            id
        };
        let ret = self.method_ret(func, span);
        let params = self.funcs[func.0 as usize].params.clone();
        let mut coerced: Vec<hir::Expr> = args
            .into_iter()
            .enumerate()
            .map(|(i, a)| match params.get(i) {
                Some(&p) => self.coerce(a, p),
                None => a,
            })
            .collect();
        for &p in params.iter().skip(coerced.len()) {
            coerced.push(mk(ExprKind::Const(Const::Undefined), p, span));
        }
        mk(
            ExprKind::Call {
                func,
                args: coerced,
            },
            ret,
            span,
        )
    }

    /// Centralized dispatch for atomic compiler intrinsics (`__jsonParse`,
    /// `__hash`, `__dateNow`, `__regex*`, etc.).
    pub(crate) fn dispatch_intrinsic_fn(
        &mut self,
        ctx: &mut FnCtx,
        which: IntrinsicFn,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        match which {
            IntrinsicFn::JsonParse => self.json_parse(ctx, type_args, args, span),
            IntrinsicFn::JsonStringify => self.json_stringify(ctx, args, span),
            IntrinsicFn::Hash => {
                if let [arg] = args {
                    let x = self.check_expr(ctx, arg, None);
                    let (op, x) = match x.ty {
                        Ty::Str => (Intrinsic::HashStr, x),
                        t if t.is_numeric() => (Intrinsic::HashNum, self.coerce(x, Ty::F64)),
                        Ty::Bool => (Intrinsic::HashNum, self.coerce(x, Ty::F64)),
                        t if t.is_union() || t.is_dynamic() => (Intrinsic::HashValue, x),
                        _ => (Intrinsic::HashRef, x),
                    };
                    mk(ExprKind::Intrinsic { op, args: vec![x] }, Ty::I32, span)
                } else {
                    self.error(codes::ARG_COUNT, "`__hash` takes 1 argument", span);
                    error_expr(span)
                }
            }
            IntrinsicFn::DateNow | IntrinsicFn::PerfNow => {
                let op = if which == IntrinsicFn::DateNow {
                    Intrinsic::DateNow
                } else {
                    Intrinsic::PerfNow
                };
                mk(
                    ExprKind::Intrinsic {
                        op,
                        args: Vec::new(),
                    },
                    Ty::F64,
                    span,
                )
            }
            IntrinsicFn::ArrayReserve => {
                let a = self.check_expr(ctx, &args[0], None);
                let n = self.check_expr(ctx, &args[1], Some(Ty::F64));
                let n = self.coerce(n, Ty::F64);
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::ArrayReserve,
                        args: vec![a, n],
                    },
                    Ty::Void,
                    span,
                )
            }
            IntrinsicFn::WeakRefNew => {
                let target = self.check_expr(ctx, &args[0], None);
                let target = if target.ty.is_reference() {
                    target
                } else {
                    self.coerce(target, Ty::Any)
                };
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::WeakRefNew,
                        args: vec![target],
                    },
                    Ty::Any,
                    span,
                )
            }
            IntrinsicFn::WeakRefDeref => {
                let target_ty = self.resolve_type(&type_args[0]);
                let cell = self.check_expr(ctx, &args[0], None);
                let ret = Ty::union([target_ty, Ty::Undefined]);
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::WeakRefDeref,
                        args: vec![cell],
                    },
                    ret,
                    span,
                )
            }
            IntrinsicFn::EphemeronNew => {
                let key = self.check_expr(ctx, &args[0], None);
                let key = if key.ty.is_reference() {
                    key
                } else {
                    self.coerce(key, Ty::Any)
                };
                let val = self.check_expr(ctx, &args[1], None);
                let val = if val.ty.is_reference() {
                    val
                } else {
                    let u = Ty::union([val.ty, Ty::Undefined]);
                    self.coerce(val, u)
                };
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::EphemeronNew,
                        args: vec![key, val],
                    },
                    Ty::Any,
                    span,
                )
            }
            IntrinsicFn::EphemeronKey => {
                let key_ty = self.resolve_type(&type_args[0]);
                let ep = self.check_expr(ctx, &args[0], None);
                let ret = Ty::union([key_ty, Ty::Undefined]);
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::EphemeronKey,
                        args: vec![ep],
                    },
                    ret,
                    span,
                )
            }
            IntrinsicFn::EphemeronVal => {
                let val_ty = self.resolve_type(&type_args[0]);
                let ep = self.check_expr(ctx, &args[0], None);
                let ret = Ty::union([val_ty, Ty::Undefined]);
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::EphemeronVal,
                        args: vec![ep],
                    },
                    ret,
                    span,
                )
            }
            IntrinsicFn::EphemeronSetVal => {
                let ep = self.check_expr(ctx, &args[0], None);
                let val = self.check_expr(ctx, &args[1], None);
                let val = if val.ty.is_reference() {
                    val
                } else {
                    let u = Ty::union([val.ty, Ty::Undefined]);
                    self.coerce(val, u)
                };
                mk(
                    ExprKind::Intrinsic {
                        op: Intrinsic::EphemeronSetVal,
                        args: vec![ep, val],
                    },
                    Ty::Void,
                    span,
                )
            }
            IntrinsicFn::RegexCompile
            | IntrinsicFn::RegexExec
            | IntrinsicFn::RegexExecParts
            | IntrinsicFn::RegexNames
            | IntrinsicFn::RegexReplace
            | IntrinsicFn::ToExecArray
            | IntrinsicFn::ToMatchArray
            | IntrinsicFn::ToIndicesArray => self
                .regex_builtin(ctx, which, args, span)
                .unwrap_or_else(|| error_expr(span)),
        }
    }
}
