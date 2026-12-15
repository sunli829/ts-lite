//! Centralized compiler-to-prelude HIR calls and atomic compiler intrinsics.
//!
//! Instead of synthesizing `ast::ExprKind::Call` nodes with magic `"__*"`
//! strings during type checking, built-in operations invoke prelude classes
//! (`__Array`, `__Object`, `__symbol`, `RegExp`) and helpers directly at the
//! HIR level.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, Const, ExprKind, FuncId, Ty};
use tsl_syntax::ast;

use crate::{
    class::StaticMember,
    expr::{error_expr, mk},
    generics::GenericSig,
    Binding, CheckState, Checker, FnCtx, RetMode,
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

/// Compiler intrinsics invoked from prelude code: `__jsonParse` and
/// `__jsonStringify` (code generated for the target type; to be replaced by
/// type reflection, design doc 11.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntrinsicFn {
    JsonParse,
    JsonStringify,
    /// `__sameType<U>(x)`: `x` itself when its type is `U` in this
    /// instance of a generic body; otherwise the branch is unreachable by
    /// construction and throws (decided at compile time, no run-time check).
    SameType,
}

impl IntrinsicFn {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "__jsonParse" => Some(Self::JsonParse),
            "__jsonStringify" => Some(Self::JsonStringify),
            "__sameType" => Some(Self::SameType),
            _ => None,
        }
    }

    pub(crate) fn accepts_type_args(self) -> bool {
        matches!(self, Self::JsonParse | Self::SameType)
    }
}

/// Internal top-level prelude functions still called directly by compiler
/// lowerings (never via synthetic AST).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreludeFn {
    ToNumber,
}

impl PreludeFn {
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::ToNumber => "__toNumber",
        }
    }
}

impl Checker<'_> {
    /// The body of a function of a native module the prelude declares
    /// (`FnDecl::native`): the module's primitive applied to the
    /// parameters, with the declared types (of this instance, when generic).
    pub(crate) fn native_body(&mut self, id: FuncId, f: &ast::FnDecl) {
        let (module, name) = f.native.as_ref().expect("a native function");
        let span = f.span;
        let prim = self
            .hosts
            .iter()
            .find(|h| h.module.as_deref() == Some(module.as_str()) && h.name == *name)
            .and_then(|h| h.prim);
        let info = &self.funcs[id.0 as usize];
        let tys = info.params.clone();
        let ret = info.ret.unwrap_or(Ty::Error);
        let display_name = info.name.clone();
        let mut ctx = self.method_ctx(None, None, RetMode::Known(ret));
        let params: Vec<hir::LocalId> = f
            .params
            .iter()
            .zip(&tys)
            .map(|(p, &t)| ctx.add_local(&p.name.name, t))
            .collect();
        let args: Vec<hir::Expr> = params
            .iter()
            .zip(&tys)
            .map(|(&l, &t)| mk(ExprKind::Load(hir::Place::Local(l)), t, span))
            .collect();
        let value = match prim {
            Some(hir::Prim::Intrinsic(op)) => mk(ExprKind::Intrinsic { op, args }, ret, span),
            Some(hir::Prim::Math(op)) => mk(ExprKind::Math { op, args }, ret, span),
            None => {
                self.error(
                    codes::NO_EXPORT,
                    format!("module `{module}` has no primitive `{name}`"),
                    f.name.span,
                );
                error_expr(span)
            }
        };
        let body = if ret == Ty::Void {
            vec![hir::Stmt::Expr(value)]
        } else {
            vec![hir::Stmt::Return(Some(value))]
        };
        let info = &mut self.funcs[id.0 as usize];
        info.state = CheckState::Done;
        info.hir = Some(hir::Function {
            name: display_name,
            params,
            ret,
            locals: ctx.locals,
            body,
            span,
            captures: None,
        });
    }

    /// Looks up a prelude class and ensures it is resolved.
    pub(crate) fn prelude_class(&mut self, which: PreludeClass) -> Option<usize> {
        let Binding::Class(c) = self.prelude_get(which.symbol())? else {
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
        let Some(Binding::Func(id)) = self.prelude_get(name) else {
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
    /// `__toExecArray`, etc.).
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
            IntrinsicFn::SameType => self.same_type(ctx, type_args, args, span),
        }
    }

    /// `__sameType<U>(x)` (see [`IntrinsicFn::SameType`]).
    fn same_type(
        &mut self,
        ctx: &mut FnCtx,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let ([t], [arg]) = (type_args, args) else {
            self.error(
                codes::ARG_COUNT,
                "`__sameType` takes 1 type argument and 1 argument",
                span,
            );
            return crate::expr::error_expr(span);
        };
        let target = self.resolve_type_in(ctx, t);
        let x = self.check_expr(ctx, arg, None);
        if x.ty == target || x.ty == Ty::Error || target == Ty::Error {
            let mut x = x;
            x.ty = target;
            return x;
        }
        let e = |kind| ast::Expr { kind, span };
        let fail = ast::Stmt {
            kind: ast::StmtKind::Throw(e(ast::ExprKind::New {
                class: ast::Ident {
                    name: "TypeError".into(),
                    span,
                },
                type_args: Vec::new(),
                args: vec![e(ast::ExprKind::Str("unreachable: types differ".into()))],
            })),
            span,
        };
        let mut stmts = vec![hir::Stmt::Expr(x)];
        self.check_stmt(ctx, &fail, &mut stmts);
        hir::Expr {
            kind: hir::ExprKind::Seq {
                stmts,
                value: Box::new(crate::zero_value(target, span)),
            },
            ty: target,
            span,
        }
    }
}
