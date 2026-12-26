//! Type expressions resolved in scope.

use tsl_diagnostics::{codes, map::HashMap};
use tsl_hir::{GlobalId, Ty};
use tsl_syntax::ast;

use super::{all_defaulted, typeops, Binding, Checker, FnCtx, RetMode};

impl<'a> Checker<'a> {
    /// Resolves a type annotation.
    pub(super) fn resolve_type(&mut self, t: &ast::TypeExpr) -> Ty {
        let id = match t {
            ast::TypeExpr::Named(id) => {
                if let Some(t) = self.type_param(&id.name) {
                    return t;
                }
                id
            }
            ast::TypeExpr::Array(elem, _) => return self.array_type(elem),
            ast::TypeExpr::Generic { name, args, .. }
                if name.name == ast::DEFINITE_TYPE && args.len() == 1 =>
            {
                return self.resolve_type(&args[0]);
            }
            ast::TypeExpr::ReadonlyArray(elem, _) => {
                return match self.array_type(elem).elem() {
                    Some(e) => Ty::readonly_array(e),
                    None => Ty::Error,
                };
            }
            ast::TypeExpr::Object(members, span) => return self.object_type(members, *span),
            ast::TypeExpr::Intersection(members, span) => {
                let tys: Vec<Ty> = members.iter().map(|m| self.resolve_type(m)).collect();
                return self.intersection_type(tys, *span);
            }
            ast::TypeExpr::Union(members, span) => {
                let tys: Vec<Ty> = members.iter().map(|m| self.resolve_type(m)).collect();
                // As in tsc, `never` adds nothing to a union, and `void` in
                // one (`void | Promise<void>`) is `undefined`.
                let tys: Vec<Ty> = tys
                    .into_iter()
                    .filter(|t| *t != Ty::Never)
                    .map(|t| if t == Ty::Void { Ty::Undefined } else { t })
                    .collect();
                if tys.is_empty() {
                    return Ty::Never;
                }
                if tys.len() == 1 {
                    return tys[0];
                }
                if tys.iter().any(|t| !t.is_value()) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        "a union cannot contain `void` or `never`",
                        *span,
                    );
                    return Ty::Error;
                }
                return Ty::union(tys);
            }
            ast::TypeExpr::Func {
                type_params,
                params,
                ret,
                rest,
                ..
            } => {
                if !type_params.is_empty() {
                    let mut env = Vec::with_capacity(type_params.len());
                    for tp in type_params {
                        let bound = tp
                            .default
                            .as_ref()
                            .or(tp.constraint.as_ref())
                            .map(|t| self.with_type_env(&env, |this| this.resolve_type(t)))
                            .unwrap_or(Ty::Unknown);
                        env.push((tp.name.name.clone(), bound));
                    }
                    return self.with_type_env(&env, |this| {
                        let ps = params.iter().map(|p| this.resolve_type(p)).collect();
                        let r = this.resolve_type(ret);
                        Ty::func_rest(ps, r, *rest)
                    });
                }
                let ps = params.iter().map(|p| self.resolve_type(p)).collect();
                let r = self.resolve_type(ret);
                return Ty::func_rest(ps, r, *rest);
            }
            ast::TypeExpr::Ctor {
                params,
                ret,
                rest,
                is_abstract,
                ..
            } => {
                let ps = params.iter().map(|p| self.resolve_type(p)).collect();
                let r = self.resolve_type(ret);
                return self.ctor_type(ps, r, *rest, *is_abstract);
            }
            ast::TypeExpr::Internal(raw, _) => return Ty::from_raw(*raw),
            ast::TypeExpr::Predicate(p) => {
                // Validate the predicate target type if present.
                if let Some(ty) = &p.ty {
                    let _ = self.resolve_type(ty);
                }
                return if p.asserts { Ty::Void } else { Ty::Bool };
            }
            ast::TypeExpr::Infer { name, span, .. } => {
                if let Some(t) = self.type_param(&name.name) {
                    return t;
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "`infer {}` can only appear inside the `extends` clause of a conditional type",
                        name.name
                    ),
                    *span,
                );
                return Ty::Error;
            }
            ast::TypeExpr::Literal(..)
            | ast::TypeExpr::Tuple(..)
            | ast::TypeExpr::KeyOf(..)
            | ast::TypeExpr::TypeOf(_)
            | ast::TypeExpr::TypeOfGeneric { .. }
            | ast::TypeExpr::Index { .. }
            | ast::TypeExpr::Conditional { .. }
            | ast::TypeExpr::Mapped { .. }
            | ast::TypeExpr::TemplateLiteral { .. } => return self.resolve_type_op(t),
            ast::TypeExpr::Generic { name, args, span } => {
                if self.is_builtin_type(name, "Array") && args.len() == 1 {
                    return self.array_type(&args[0]);
                }
                if let Some(t) = self.builtin_generic(name, args) {
                    return t;
                }
                return self.resolve_generic(name, args, *span);
            }
        };
        // (The integer types and `f32` / `f64` are the prelude's and the
        // extensions' only: user code has only `number`, design doc 1.3.)
        let internal = matches!(id.name.as_str(), "f64" | "f32" | "i32" | "i64" | "u8")
            && self.in_prelude(id.span);
        match id.name.as_str() {
            "number" => Ty::F64,
            "f64" if internal => Ty::F64,
            "f32" if internal => Ty::F32,
            "i32" if internal => Ty::I32,
            "i64" if internal => Ty::I64,
            "u8" if internal => Ty::U8,
            "boolean" => Ty::Bool,
            "string" => Ty::Str,
            "void" => Ty::Void,
            "never" => Ty::Never,
            "null" => Ty::Null,
            "undefined" => Ty::Undefined,
            "any" => Ty::Any,
            "unknown" => Ty::Unknown,
            "object" => Ty::AnyObject,
            "symbol" => match self.prelude_get("__symbol").as_ref() {
                Some(Binding::Class(c)) => self.classes[*c].ty,
                _ => {
                    self.error(codes::UNKNOWN_TYPE, "`symbol` is not available", id.span);
                    Ty::Error
                }
            },
            // `bigint` is the prelude's class `__bigint` (see
            // `prelude/bigint.ts`).
            "bigint" => match self.prelude_get("__bigint").as_ref() {
                Some(Binding::Class(c)) => self.classes[*c].ty,
                _ => {
                    self.error(codes::UNKNOWN_TYPE, "`bigint` is not available", id.span);
                    Ty::Error
                }
            },
            other
                if matches!(
                    self.type_get(other),
                    Some(
                        Binding::Class(_)
                            | Binding::Interface(_)
                            | Binding::Alias(_)
                            | Binding::HostClass(_)
                            | Binding::Enum(_)
                    )
                ) =>
            {
                match self.type_get(other) {
                    Some(Binding::HostClass(h)) => self.hosts[h.0 as usize].ret,
                    Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => {
                        if all_defaulted(&self.classes[c].type_params) {
                            self.resolve_generic(id, &[], id.span)
                        } else {
                            self.needs_type_args(id)
                        }
                    }
                    Some(Binding::Interface(i)) if !self.ifaces[i].type_params.is_empty() => {
                        if all_defaulted(&self.ifaces[i].type_params) {
                            self.resolve_generic(id, &[], id.span)
                        } else {
                            self.needs_type_args(id)
                        }
                    }
                    Some(Binding::Class(c)) => self.classes[c].ty,
                    Some(Binding::Interface(i)) => self.ifaces[i].ty,
                    Some(Binding::Alias(item)) => self.resolve_alias(id, item),
                    Some(Binding::Enum(e)) => self.enums[e].ty,
                    _ => unreachable!(),
                }
            }
            // Regular expression matches (C6b): arrays of
            // `string | undefined` with `index` / `input` / `groups`.
            "RegExpMatchArray" => Ty::match_array(false),
            "RegExpExecArray" => Ty::match_array(true),
            "RegExpIndicesArray" => {
                let pair = crate::typeops::tuple_type(vec![Ty::F64, Ty::F64]);
                Ty::match_indices(Ty::union([pair, Ty::Undefined]))
            }
            other
                if self
                    .failed_imports
                    .contains(&(id.span.file, other.to_string())) =>
            {
                Ty::Error
            }
            other => {
                self.error(
                    codes::UNKNOWN_TYPE,
                    format!("cannot find type `{other}`"),
                    id.span,
                );
                Ty::Error
            }
        }
    }

    fn array_type(&mut self, elem: &ast::TypeExpr) -> Ty {
        let e = self.resolve_type(elem);
        // `never[]` is the empty array (and the empty tuple).
        if !e.is_value() && e != Ty::Never {
            self.error(
                codes::TYPE_MISMATCH,
                format!("arrays cannot hold `{e}` values"),
                elem.span(),
            );
            return Ty::Error;
        }
        if e == Ty::Error {
            return Ty::Error;
        }
        Ty::array(e)
    }

    /// Resolves a type annotation inside a function body: `typeof x` may
    /// name a local variable (of this function or an enclosing one).
    pub(crate) fn resolve_type_in(&mut self, ctx: &FnCtx, t: &ast::TypeExpr) -> Ty {
        if !typeops::has_typeof(t) {
            return self.resolve_type(t);
        }
        let locals = self.typeof_locals_of(ctx);
        let saved = std::mem::replace(&mut self.typeof_locals, locals);
        let ty = self.resolve_type(t);
        self.typeof_locals = saved;
        ty
    }

    /// The local variables `typeof x` may name in a function body (of this
    /// function or an enclosing one), with their types.
    pub(crate) fn typeof_locals_of(&self, ctx: &FnCtx) -> HashMap<String, Ty> {
        let mut locals = HashMap::default();
        for c in self.outer.iter().chain([ctx]) {
            for scope in &c.scopes {
                for (name, b) in scope {
                    match b {
                        Binding::Local { id, .. } => {
                            let ty = c.locals[id.0 as usize].ty;
                            locals.insert(name.clone(), ty);
                        }
                        _ => {
                            locals.remove(name);
                        }
                    }
                }
            }
        }
        locals
    }

    /// The type of module variable `id` declared without a type, for
    /// `typeof`, before its initializer is checked: its initializer's type,
    /// found by a probe (`None` when it has none, or refers to itself).
    /// `const_only`: for `const` declarations only (whose type is that of
    /// the initializer, unlike an evolving `let`).
    pub(crate) fn global_type_on_demand(&mut self, id: GlobalId, const_only: bool) -> Option<Ty> {
        let span = self.globals[id.0 as usize].span;
        let module = self.module;
        // A declared type not resolved yet (named by `typeof` in an
        // earlier declaration).
        let declared = module.items.iter().enumerate().find_map(|(k, i)| match i {
            ast::Item::Stmt(ast::Stmt {
                kind: ast::StmtKind::Let { ty: Some(t), .. },
                span: s,
            }) if *s == span => Some((k, t)),
            _ => None,
        });
        if let Some((k, t)) = declared {
            if !self.typeof_pending.insert(id) {
                return None;
            }
            let ns = self.item_ns(k);
            let ty = self.with_ns(ns, |this| this.resolve_type(t));
            self.typeof_pending.remove(&id);
            self.globals[id.0 as usize].ty = Some(ty);
            return Some(ty).filter(|t| *t != Ty::Error);
        }
        let (init, kind) = module.items.iter().find_map(|i| match i {
            ast::Item::Stmt(ast::Stmt {
                kind:
                    ast::StmtKind::Let {
                        init: Some(e),
                        ty: None,
                        kind,
                        ..
                    },
                span: s,
            }) if *s == span => Some((e, *kind)),
            _ => None,
        })?;
        if const_only && kind != ast::LetKind::Const {
            return None;
        }
        if let Some(&t) = self.on_demand_types.get(&id) {
            return Some(t);
        }
        if !self.typeof_pending.insert(id) {
            return None;
        }
        // (Imported functions it calls linked first: it may be needed while
        // signatures are declared.)
        if self.typeof_pending.len() == 1 {
            self.link_modules(false);
        }
        let before = self.diags.len();
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
        let mut ty = None;
        self.probe(&mut ctx, None, |this, ctx| {
            this.keep_literals = kind == ast::LetKind::Const;
            ty = Some(this.check_expr(ctx, init, None).ty);
        });
        // (Not known when its initializer has errors here: a part of its
        // type may be missing.)
        let failed = self.has_errors_since(before);
        self.diags.truncate(before);
        self.typeof_pending.remove(&id);
        let ty = ty.filter(|t| *t != Ty::Error && !failed)?;
        self.on_demand_types.insert(id, ty);
        Some(ty)
    }
}
