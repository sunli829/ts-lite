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

/// Whether values of type `ty` are built-in values that may be interface
/// values, their methods being those of their prototype: strings and
/// arrays.
pub(crate) fn is_builtin_impl(ty: Ty) -> bool {
    ty == Ty::Str || (ty.elem().is_some() && !ty.is_union())
}

impl Checker<'_> {
    /// The prototype method `name` of built-in values of type `recv`
    /// (strings and arrays), instantiated for `recv`: what implements
    /// interface method `name` for such values. Overloaded methods are not
    /// considered.
    pub(crate) fn proto_method_for(&mut self, recv: Ty, name: &str) -> Option<FuncId> {
        if !is_builtin_impl(recv) {
            return None;
        }
        match name {
            "get#length" => return Some(self.length_thunk(recv, false)),
            "set#length" => return Some(self.length_thunk(recv, true)),
            _ => {}
        }
        let class = proto_class(recv)?;
        let template = *self
            .proto_methods
            .get(&(class.to_string(), name.to_string()))?;
        if self.funcs[template.0 as usize].type_params.is_empty() {
            return Some(template);
        }
        let FuncSource::Function(item) = self.funcs[template.0 as usize].source else {
            return None;
        };
        let module = self.module;
        let ast::Item::Function(decl) = &module.items[item] else {
            return None;
        };
        if !decl.overloads.is_empty() {
            return None;
        }
        // The type arguments from the receiver (parameter `this`).
        let vars: std::collections::HashSet<String> = decl
            .type_params
            .iter()
            .map(|p| p.name.name.clone())
            .collect();
        let mut bindings = std::collections::HashMap::new();
        let this = crate::generics::arg_type_expr(&decl.params, 0)?;
        let ns = self.item_ns(item);
        self.with_ns(ns, |c| c.unify_te(this, recv, &vars, &mut bindings));
        let tys = decl
            .type_params
            .iter()
            .map(|p| bindings.get(&p.name.name).copied())
            .collect::<Option<Vec<_>>>()?;
        self.instantiate_fn(template, tys, Span::default())
    }

    /// The accessor of property `length` of built-in values of type `recv`
    /// (a string or an array) for interface values: the getter gives the
    /// length as a `number`; the setter assigns it (`Intrinsic::SetLength`:
    /// shortens an array, throws for a string).
    fn length_thunk(&mut self, recv: Ty, setter: bool) -> FuncId {
        if let Some(&id) = self.length_thunks.get(&(recv, setter)) {
            return id;
        }
        let span = Span::default();
        let mk = |kind, ty| hir::Expr { kind, ty, span };
        let this = mk(ExprKind::Load(hir::Place::Local(hir::LocalId(0))), recv);
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: recv,
            boxed: false,
        }];
        let (params, ret, body) = if setter {
            locals.push(hir::Local {
                name: "v".into(),
                ty: Ty::F64,
                boxed: false,
            });
            let v = mk(ExprKind::Load(hir::Place::Local(hir::LocalId(1))), Ty::F64);
            let set = mk(
                ExprKind::Intrinsic {
                    op: hir::Intrinsic::SetLength,
                    args: vec![this, v],
                },
                Ty::Void,
            );
            (
                vec![Ty::F64],
                Ty::Void,
                vec![hir::Stmt::Expr(set), hir::Stmt::Return(None)],
            )
        } else {
            let len = if recv == Ty::Str {
                ExprKind::StrLen(Box::new(this))
            } else {
                ExprKind::ArrayLen(Box::new(this))
            };
            let len = mk(ExprKind::Convert(Box::new(mk(len, Ty::I32))), Ty::F64);
            (Vec::new(), Ty::F64, vec![hir::Stmt::Return(Some(len))])
        };
        let name = format!(
            "{}.prototype.{}#length",
            proto_class(recv).unwrap_or("Array"),
            if setter { "set" } else { "get" }
        );
        let id = FuncId(self.funcs.len() as u32);
        let mut all = vec![recv];
        all.extend(params.iter().copied());
        self.funcs.push(crate::FuncInfo {
            name: name.clone(),
            source: FuncSource::Abstract,
            params: all,
            ret: Some(ret),
            state: crate::CheckState::Done,
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(hir::LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: None,
            }),
            exported: false,
            this_class: None,
            class_scope: None,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        self.length_thunks.insert((recv, setter), id);
        id
    }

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
