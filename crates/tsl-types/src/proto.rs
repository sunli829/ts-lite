//! Methods given to built-in types by `X.prototype.m = function (this: T,
//! ...) { ... };` (`FnDecl::proto`). Only the prelude may do this: built-in
//! types are not extended or patched by programs (a function taking the
//! value does the same without changing every program's strings).
//!
//! The assignment is a declaration: `x.m(args)` on a value of the type `X`
//! denotes is a direct call of the function with `x` as its first argument
//! (the receiver, parameter `this`), so it is inlined like any other call.

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, Ty};
use tsl_syntax::ast;

use crate::{expr::error_expr, generics::GenericSig, Checker, FnCtx, FuncSource};

/// The built-in constructors whose prototypes can be given methods.
pub(crate) const PROTO_CLASSES: [&str; 4] = ["String", "Number", "Boolean", "Array"];

/// The constructor whose prototype has the methods of values of type `ty`.
fn proto_class(ty: Ty) -> Option<&'static str> {
    if ty == Ty::Str {
        Some("String")
    } else if ty.is_numeric() {
        Some("Number")
    } else if ty == Ty::Bool {
        Some("Boolean")
    } else if ty.elem().is_some() {
        Some("Array")
    } else {
        None
    }
}

impl Checker<'_> {
    /// Records the prototype method `f` declared as `id`.
    pub(crate) fn declare_proto(&mut self, f: &ast::FnDecl, id: FuncId) {
        let Some((class, method)) = &f.proto else {
            return;
        };
        if !self.in_prelude(f.span) {
            self.diags.push(
                tsl_diagnostics::Diagnostic::error(
                    codes::PROTOTYPE,
                    "modifying a prototype at run time is not supported",
                )
                .with_span(f.name.span)
                .with_help(format!(
                    "write a function taking the value instead, e.g. `function {method}(x: ...)`"
                )),
            );
            return;
        }
        if !PROTO_CLASSES.contains(&class.as_str()) {
            self.error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "methods can be added only to the prototypes of `String`, `Number`, \
                     `Boolean` and `Array`, not `{class}`"
                ),
                f.name.span,
            );
            return;
        }
        self.funcs[id.0 as usize].name = format!("{class}.prototype.{method}");
        // A later declaration replaces an earlier one (as an assignment
        // would).
        self.proto_methods
            .insert((class.clone(), method.clone()), id);
    }

    /// `obj.method(args)` for a method added to the prototype of `obj`'s
    /// type; `Err` gives the receiver back when there is none.
    pub(crate) fn proto_call(
        &mut self,
        ctx: &mut FnCtx,
        obj: hir::Expr,
        method: &ast::Ident,
        args: &[ast::Expr],
        span: Span,
    ) -> Result<hir::Expr, hir::Expr> {
        let Some(class) = proto_class(obj.ty) else {
            return Err(obj);
        };
        let Some(&template) = self
            .proto_methods
            .get(&(class.to_string(), method.name.clone()))
        else {
            return Err(obj);
        };
        let name = format!("{class}.prototype.{}", method.name);
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            unreachable!("prototype methods are top-level functions")
        };
        let module = self.module;
        let ast::Item::Function(decl) = &module.items[item] else {
            unreachable!()
        };
        let generic = !self.funcs[template.0 as usize].type_params.is_empty();
        let mut overload_ret = None;
        let (func, checked) = if !decl.overloads.is_empty() {
            let Some((env, ret, checked)) = self.match_generic_overload(
                ctx,
                &name,
                &decl.overloads,
                &[],
                &[],
                args,
                span,
                Some(obj.ty),
            ) else {
                return Ok(error_expr(span));
            };
            overload_ret = Some(ret);
            let func = if generic {
                let mut all = vec![Some(obj.clone())];
                all.extend(checked.iter().cloned());
                let tys = self.infer_impl_type_args(
                    &decl.type_params,
                    &decl.params,
                    decl.ret.as_ref(),
                    &[],
                    &env,
                    ret,
                    &all,
                );
                match self.instantiate_fn(template, tys, span) {
                    Some(f) => f,
                    None => return Ok(error_expr(span)),
                }
            } else {
                template
            };
            (func, checked)
        } else if generic {
            let sig = GenericSig {
                name: &name,
                type_params: &decl.type_params,
                params: &decl.params,
                ret: decl.ret.as_ref(),
                outer: Vec::new(),
            };
            let Some((tys, checked)) =
                self.infer_call_with_first(ctx, &sig, obj.ty, &[], args, span)
            else {
                return Ok(error_expr(span));
            };
            if tys.contains(&Ty::Error) {
                return Ok(error_expr(span));
            }
            let Some(func) = self.instantiate_fn(template, tys, span) else {
                return Ok(error_expr(span));
            };
            (func, checked)
        } else {
            (template, Vec::new())
        };
        // A version for this number of rest arguments, if any.
        let spread = args
            .iter()
            .any(|a| matches!(a.kind, ast::ExprKind::Spread(_)));
        let func = self
            .rest_spec_n(func, args.len() + 1, spread)
            .unwrap_or(func);
        let ret = self.method_ret(func, span);
        let (callee, all) = self.finish_call_with_first(ctx, &name, func, obj, args, checked, span);
        let call = hir::Expr {
            kind: ExprKind::Call {
                func: callee,
                args: all,
            },
            ty: ret,
            span,
        };
        // The type the matching overload signature gives.
        Ok(match overload_ret {
            Some(t) if t != ret => self.coerce(call, t),
            _ => call,
        })
    }
}
