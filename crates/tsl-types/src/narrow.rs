//! Nullable and union types: conversions and flow-sensitive narrowing.
//!
//! Narrowing state is a map from *paths* (a local variable, or a field of
//! a local or of `this`) to their narrowed type. Branches start from a
//! copy of the state with the condition's facts applied and are merged at
//! join points; a branch that cannot complete (return, break, ...) does
//! not contribute. Loops drop the facts about paths assigned in the loop.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, LocalId, Place, Ty, TyKind, TypeTest};
use tsl_syntax::ast;

use crate::{Binding, Checker, FnCtx};

/// Whether a non-union type has a given property or method name (for `in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropPresence {
    Always,
    Maybe,
    Never,
}

/// What can be narrowed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum NKey {
    Local(LocalId),
    Global(hir::GlobalId),
    Capture(u32),
    /// `x.a.b...` (non-empty path of property names).
    Field(Base, Vec<String>),
    /// A local declared without a value that may not be assigned yet (the
    /// type is unused). Unlike facts, these survive a merge if either
    /// branch has them.
    Unassigned(LocalId),
}

/// The object of a narrowed field path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Base {
    This,
    Local(LocalId),
    Global(hir::GlobalId),
    Capture(u32),
}

pub(crate) type Facts = Vec<(NKey, Ty)>;

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// Whether values of the type are stored as they are in a union (all
/// references); numbers and booleans are boxed.
pub(crate) fn is_boxed_in_union(t: Ty) -> bool {
    !t.is_reference()
}

impl Checker<'_> {
    // ----- conversions -----

    /// Converts `e` to the union type `target` if one of its members
    /// accepts `e`.
    pub(crate) fn coerce_to_union(
        &mut self,
        e: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let members = target.members();
        if e.ty.is_nullish() {
            if members.contains(&e.ty) {
                let mut e = e;
                e.ty = target;
                return Ok(e);
            }
            return Err(e);
        }
        if e.ty.is_union() {
            // A union is accepted when each of its members is a member of
            // the target, or a reference to a subtype of one (the
            // representation is the same).
            let to_object = members.contains(&Ty::AnyObject);
            if e.ty.members().iter().all(|m| {
                members.contains(m)
                    || members.iter().any(|t| m.lit_within(*t))
                    || (m.is_reference()
                        && !m.is_nullish()
                        && members.iter().any(|t| {
                            self.upcasts_to(*m, *t)
                                || (t.is_structural()
                                    && self.structural_mismatch(*m, *t) == Some(None))
                        }))
                    || (to_object && self.is_non_primitive(*m))
            }) {
                for m in e.ty.members() {
                    if crate::proto::is_builtin_impl(m) {
                        for t in members.iter().filter(|t| t.is_structural()) {
                            if self.structural_mismatch(m, *t) == Some(None) {
                                self.note_builtin_impl(m, *t, e.span);
                            }
                        }
                    }
                }
                // (Wrapped: an expression whose lowering depends on its
                // type, a checked cast, keeps it.)
                if !matches!(e.kind, ExprKind::Load(_) | ExprKind::Const(_)) {
                    let span = e.span;
                    return Ok(mk(
                        ExprKind::Seq {
                            stmts: Vec::new(),
                            value: Box::new(e),
                        },
                        target,
                        span,
                    ));
                }
                let mut e = e;
                e.ty = target;
                return Ok(e);
            }
            return Err(e);
        }
        let exact = members
            .iter()
            .copied()
            .find(|m| *m == e.ty || e.ty.lit_within(*m));
        let member = match exact {
            Some(m) => Some(m),
            None => members.iter().copied().find(|m| {
                !m.is_nullish()
                    && (e.ty.widens_to(*m)
                        || self.upcasts_to(e.ty, *m)
                        || (*m == Ty::AnyObject && self.is_non_primitive(e.ty))
                        || (m.is_structural() && self.structural_mismatch(e.ty, *m) == Some(None)))
            }),
        };
        let Some(m) = member else {
            return Err(e);
        };
        let e = if e.ty == m { e } else { self.coerce(e, m) };
        let span = e.span;
        if is_boxed_in_union(m) {
            Ok(mk(ExprKind::BoxValue(Box::new(e)), target, span))
        } else if !matches!(e.kind, ExprKind::Load(_) | ExprKind::Const(_)) {
            // The expression keeps its own type: lowering may depend on it
            // (a new array needs its element type, a conversion its result
            // type).
            Ok(mk(
                ExprKind::Seq {
                    stmts: Vec::new(),
                    value: Box::new(e),
                },
                target,
                span,
            ))
        } else {
            let mut e = e;
            e.ty = target;
            Ok(e)
        }
    }

    /// The type a variable declared with union type `declared` has after
    /// its initializer of type `it`: `it` (`let x: T | null = new T()`), or
    /// for a function adapted to a member of another signature (`() =>
    /// boolean` for `(() => boolean | undefined) | undefined`) that member,
    /// as TypeScript narrows to the members the value is assignable to.
    pub(crate) fn declared_narrowing(&mut self, it: Ty, declared: Ty) -> Option<Ty> {
        if !declared.is_union() || it == declared || !it.is_value() || it == Ty::Error {
            return None;
        }
        // (Each member of a union: `true | (() => boolean)` likewise.)
        let all = declared.members();
        let mut out = Vec::new();
        for m in it.members() {
            if all.contains(&m) {
                out.push(m);
                continue;
            }
            // (An object for a union of other types and one object type
            // it converts to, `{ topLeft: number }` for `number | {
            // topLeft?: number; bottomLeft?: number }`: that member, whose
            // properties it may lack, as TypeScript narrows to the
            // declared members.)
            // (An object for a dictionary among them, its copy: the
            // dictionary.)
            if matches!(m.kind_ref(), tsl_hir::TyKind::Object(_)) {
                if let Some(d) = Self::dict_member(declared) {
                    out.push(d);
                    continue;
                }
            }
            if m.is_structural() && matches!(m.kind_ref(), tsl_hir::TyKind::Object(_)) {
                let fits: Vec<Ty> = all
                    .iter()
                    .copied()
                    .filter(|d| d.is_structural() && !d.is_nullish())
                    .collect();
                if let [d] = fits[..] {
                    if self.can_coerce_to(m, d) && !self.can_coerce_to(d, m) {
                        out.push(d);
                        continue;
                    }
                }
            }
            if m.signature().is_none() {
                out.push(m);
                continue;
            }
            let fits: Vec<Ty> = all
                .iter()
                .copied()
                .filter(|d| d.signature().is_some() && self.can_coerce_to(m, *d))
                .collect();
            match fits[..] {
                [d] => out.push(d),
                _ => return None,
            }
        }
        Some(Ty::union(out)).filter(|n| *n != declared)
    }

    /// The interface types a checked cast to `to` tests for (also as
    /// elements, or with `null` / `undefined`) are accessed dynamically.
    pub(crate) fn register_cast_target(&mut self, to: Ty) {
        self.register_cast_target_in(to, &mut Vec::new());
    }

    /// [`Self::register_cast_target`]; `seen` the array types entered (a
    /// recursive type's, `type R = (T | R)[]`, once).
    fn register_cast_target_in(&mut self, to: Ty, seen: &mut Vec<Ty>) {
        let t = to.non_null();
        if t.is_union() {
            for m in t.members() {
                self.register_cast_target_in(m, seen);
            }
            return;
        }
        if t.is_dynamic() {
            return;
        }
        if let Some(e) = t.elem() {
            if !seen.contains(&t) {
                seen.push(t);
                self.register_cast_target_in(e, seen);
            }
        } else if let (Some(elems), None) = (t.tuple_fields(), t.tuple_array()) {
            // A tuple stored as an object: an array converts into a new one
            // of its class.
            let order: Vec<String> = (0..elems.len()).map(|i| i.to_string()).collect();
            self.shape_class(t, &order);
            for e in elems {
                self.register_cast_target_in(e, seen);
            }
        } else if t.is_structural() && self.class_index(t).is_none() {
            self.iface_id(t);
        }
    }

    /// Gives `e` (whose static type is a union, or nullable) the narrowed
    /// type `to`.
    /// `undefined` in the representation of `t`: the value of a variable
    /// declared without one (`let x: number;`). The extension types, which
    /// cannot hold it, get their zero.
    pub(crate) fn missing_value(&mut self, t: Ty, span: Span) -> hir::Expr {
        if t.is_reference() || !t.holds_missing() {
            return crate::zero_value(t, span);
        }
        let undefined = mk(
            ExprKind::Const(hir::Const::Undefined),
            Ty::union([t, Ty::Undefined]),
            span,
        );
        self.narrow_expr(undefined, t)
    }

    pub(crate) fn narrow_expr(&mut self, e: hir::Expr, to: Ty) -> hir::Expr {
        if e.ty == to || to == Ty::Error {
            return e;
        }
        let span = e.span;
        if e.ty.is_dynamic() && !to.is_dynamic() && to != Ty::Never {
            self.register_cast_target(to);
            return mk(ExprKind::CheckedCast(Box::new(e)), to, span);
        }
        // (Narrowed to nothing: the code is unreachable, there is nothing to
        // unbox; see `coerce` for its uses.)
        if !to.is_union()
            && to != Ty::Never
            && !to.is_nullish()
            && to != Ty::Void
            && is_boxed_in_union(to)
            && e.ty.is_union()
        {
            return mk(ExprKind::UnboxValue(Box::new(e)), to, span);
        }
        let mut e = e;
        e.ty = to;
        e
    }

    /// `e` narrowed to `to`, checked at run time: for paths a call may
    /// change (fields and module variables), unlike locals. Removing
    /// `null` / `undefined` is a `!`; other narrowing a checked cast.
    pub(crate) fn narrow_checked(&mut self, e: hir::Expr, to: Ty) -> hir::Expr {
        // (`any` as `void`: evaluated, its value dropped, as TypeScript
        // allows: an overload returning `void` of an implementation
        // returning `any`.)
        if e.ty == Ty::Any && to == Ty::Void {
            let span = e.span;
            return crate::expr::mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(e)],
                    value: Box::new(crate::expr::mk(
                        ExprKind::Const(hir::Const::Undefined),
                        Ty::Undefined,
                        span,
                    )),
                },
                Ty::Undefined,
                span,
            );
        }
        // (`unknown` to a type a value cannot be tested for, as `as` reports.)
        if e.ty.is_dynamic() && !to.is_dynamic() && to != Ty::Error && !self.castable(to) {
            let span = e.span;
            self.error(
                codes::TYPE_MISMATCH,
                format!("cannot convert `{}` to `{to}`", e.ty),
                span,
            );
            return crate::expr::error_expr(span);
        }
        if e.ty == to || to == Ty::Error || e.ty.is_dynamic() {
            return self.narrow_expr(e, to);
        }
        let span = e.span;
        if to == e.ty.non_null() {
            let ty = e.ty;
            return self.narrow_expr(mk(ExprKind::NonNull(Box::new(e)), ty, span), to);
        }
        if e.ty.is_reference() && self.castable(to) {
            self.register_cast_target(to);
            return mk(ExprKind::CheckedCast(Box::new(e)), to, span);
        }
        self.narrow_expr(e, to)
    }

    /// A clear error for using a nullable or union value where one of its
    /// members is expected.
    pub(crate) fn union_mismatch(&mut self, e: &hir::Expr, target: Ty) {
        let mut d = Diagnostic::error(
            codes::TYPE_MISMATCH,
            format!("expected `{target}`, found `{}`", e.ty),
        )
        .with_span(e.span);
        if e.ty.is_nullish() {
            let t = e.ty;
            d = d.with_help(format!(
                "`{target}` does not include `{t}`; use `{target} | {t}`"
            ));
        } else if e.ty.is_nullable() && e.ty.non_null() == target {
            d = d.with_help(format!(
                "the value may be `{}`; check it first (`if (x != null)`) or use `x!`",
                e.ty.nullish_part()
            ));
        } else {
            d = d.with_help("narrow the value first, e.g. with `typeof` or `instanceof`");
        }
        self.diags.push(d);
    }

    // ----- narrowing state -----

    pub(crate) fn narrowed(&self, ctx: &FnCtx, key: &NKey) -> Option<Ty> {
        ctx.narrow.get(key).copied()
    }

    pub(crate) fn apply_facts(&self, ctx: &mut FnCtx, facts: &Facts) {
        for (k, t) in facts {
            if matches!(k, NKey::Field(..) | NKey::Global(_)) {
                ctx.fresh.insert(k.clone(), ctx.effects);
            }
            ctx.narrow.insert(k.clone(), *t);
        }
    }

    /// A read of path `key` narrowed to `to`: checked at run time (a call
    /// may have changed the field or module variable since the test),
    /// unless nothing that could change it was checked since (see
    /// `FnCtx::fresh`).
    pub(crate) fn narrow_path_read(
        &mut self,
        ctx: &FnCtx,
        key: &NKey,
        e: hir::Expr,
        to: Ty,
    ) -> hir::Expr {
        if ctx.fresh.get(key) == Some(&ctx.effects) {
            self.narrow_expr(e, to)
        } else {
            self.narrow_checked(e, to)
        }
    }

    /// Forgets facts about a local (after it is assigned).
    pub(crate) fn forget_local(&self, ctx: &mut FnCtx, l: LocalId) {
        ctx.narrow.retain(|k, _| match k {
            NKey::Local(x) => *x != l,
            NKey::Field(Base::Local(x), _) => *x != l,
            NKey::Field(..) | NKey::Global(_) | NKey::Capture(_) | NKey::Unassigned(_) => true,
        });
    }

    /// Forgets facts about a module variable (after it is assigned).
    pub(crate) fn forget_global(&self, ctx: &mut FnCtx, g: hir::GlobalId) {
        ctx.narrow.retain(
            |k, _| !matches!(k, NKey::Global(x) | NKey::Field(Base::Global(x), _) if *x == g),
        );
    }

    /// Forgets facts about fields named `name` (after one is assigned),
    /// including any deeper path that traverses `name`.
    pub(crate) fn forget_field(&self, ctx: &mut FnCtx, name: &str) {
        ctx.narrow
            .retain(|k, _| !matches!(k, NKey::Field(_, path) if path.iter().any(|f| f == name)));
    }

    /// Merges the states at the end of two branches (`None` for a branch
    /// that cannot complete).
    pub(crate) fn merge_states(
        a: Option<HashMap<NKey, Ty>>,
        b: Option<HashMap<NKey, Ty>>,
    ) -> HashMap<NKey, Ty> {
        match (a, b) {
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => HashMap::default(),
            (Some(a), Some(b)) => {
                let unassigned: Vec<(NKey, Ty)> = a
                    .iter()
                    .chain(b.iter())
                    .filter(|(k, _)| matches!(k, NKey::Unassigned(_)))
                    .map(|(k, t)| (k.clone(), *t))
                    .collect();
                let mut m: HashMap<NKey, Ty> = a
                    .into_iter()
                    .filter_map(|(k, t)| {
                        let u = *b.get(&k)?;
                        Some((k, Ty::union([t, u])))
                    })
                    .collect();
                m.extend(unassigned);
                m
            }
        }
    }

    // ----- conditions -----

    /// How to tell apart at run time the members of the union of object
    /// types that variable `x` holds: each member's test (`None` for the
    /// last, which it is when it is no other) and the facts when it holds.
    /// By a discriminant (`x.tag === "path"`, see `discriminated_members`),
    /// or else by whether its value is one of each member's object type
    /// (members with more properties first, so `{ a; b }` is not taken
    /// for `{ a }`).
    pub(crate) fn member_split(
        &mut self,
        ctx: &mut FnCtx,
        x: &ast::Expr,
    ) -> Option<Vec<(Option<hir::Expr>, Facts)>> {
        let (key, ty) = self.path_of(ctx, x)?;
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let mut out = Vec::new();
        if let Some((name, split)) = self.discriminated_members(ty) {
            let n = split.len();
            for (i, (m, values)) in split.into_iter().enumerate() {
                let test = (i + 1 < n).then(|| {
                    let t = Self::discriminant_test(x, &name, &values);
                    self.check_expr(ctx, &t, Some(Ty::Bool))
                });
                out.push((test, vec![(key.clone(), m)]));
            }
            return Some(out);
        }
        if members
            .iter()
            .any(|m| !m.is_structural() || m.elem().is_some() || m.dict_value().is_some())
        {
            return None;
        }
        let mut sized = Vec::new();
        for m in members {
            let n = self.fields_of(m)?.len();
            sized.push((m, n));
        }
        sized.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let n = sized.len();
        for (i, (m, _)) in sized.into_iter().enumerate() {
            let test = if i + 1 < n {
                let id = self.iface_id(m);
                let v = self.check_expr(ctx, x, None);
                Some(crate::expr::mk(
                    hir::ExprKind::TypeTest {
                        expr: Box::new(v),
                        test: hir::TypeTest::Iface(id),
                    },
                    Ty::Bool,
                    x.span,
                ))
            } else {
                None
            };
            out.push((test, vec![(key.clone(), m)]));
        }
        Some(out)
    }

    /// The path an expression denotes, with its current (narrowed) type.
    pub(crate) fn path_of(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<(NKey, Ty)> {
        match &e.kind {
            // `(x = value) !== undefined`: the variable, with the type of
            // any value it may be given (its declared type).
            ast::ExprKind::Assign {
                op: None, target, ..
            } => match &target.kind {
                ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name)? {
                    Binding::Local { id: l, .. }
                        if !ctx.locals[l.0 as usize].boxed
                            || !ctx.closure_assigned.contains(&id.name) =>
                    {
                        Some((NKey::Local(l), ctx.locals[l.0 as usize].ty))
                    }
                    Binding::Global { id: g, .. } => {
                        Some((NKey::Global(g), self.globals[g.0 as usize].ty?))
                    }
                    _ => None,
                },
                _ => None,
            },
            ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name)? {
                // (A boxed variable closures assign is read with a check,
                // see `ident`.)
                Binding::Local { id: l, .. } => {
                    let key = NKey::Local(l);
                    let ty = self
                        .narrowed(ctx, &key)
                        .unwrap_or(ctx.locals[l.0 as usize].ty);
                    Some((key, ty))
                }
                // (Boxed: read with a check, see `read_capture`.)
                Binding::Captured(i) => {
                    let key = NKey::Capture(i);
                    let ty = self
                        .narrowed(ctx, &key)
                        .unwrap_or(ctx.captures[i as usize].ty);
                    Some((key, ty))
                }
                Binding::Global { id: g, .. } => {
                    let declared = self.globals[g.0 as usize].ty?;
                    let key = NKey::Global(g);
                    let ty = self.narrowed(ctx, &key).unwrap_or(declared);
                    Some((key, ty))
                }
                _ => None,
            },
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let (base, mut path, owner_ty) = match &object.kind {
                    ast::ExprKind::This if !ctx.is_lambda => {
                        (Base::This, Vec::new(), self.classes[ctx.this_class?].ty)
                    }
                    ast::ExprKind::This if ctx.lexical_this => {
                        let i = ctx.captures.iter().position(|c| c.name == "this")?;
                        (Base::Capture(i as u32), Vec::new(), ctx.captures[i].ty)
                    }
                    _ => match self.path_of(ctx, object)? {
                        (NKey::Local(l), ty) => (Base::Local(l), Vec::new(), ty),
                        (NKey::Global(g), ty) => (Base::Global(g), Vec::new(), ty),
                        (NKey::Capture(i), ty) => (Base::Capture(i), Vec::new(), ty),
                        (NKey::Field(b, p), ty) => (b, p, ty),
                        (NKey::Unassigned(_), _) => return None,
                    },
                };
                let field_ty = if let Some(c) = self.class_index(owner_ty) {
                    self.classes[c]
                        .field(&property.name)
                        .map(|(_, f)| f.ty)
                        .or_else(|| {
                            let g = crate::accessor::getter(&property.name);
                            let m = self.classes[c].method(&g)?;
                            self.funcs[m.func.0 as usize].ret
                        })?
                } else if owner_ty.is_structural() {
                    let m = self.members_of(owner_ty)?;
                    m.fields
                        .iter()
                        .find(|f| f.0 == property.name)
                        .map(|f| f.1)
                        .or_else(|| {
                            let g = crate::accessor::getter(&property.name);
                            m.methods.iter().find(|x| x.0 == g).map(|x| x.2)
                        })?
                } else {
                    return None;
                };
                path.push(property.name.clone());
                let key = NKey::Field(base, path);
                let ty = self.narrowed(ctx, &key).unwrap_or(field_ty);
                Some((key, ty))
            }
            // A tuple element by a constant index (`r[0]`): as a field.
            ast::ExprKind::Index {
                object,
                index,
                optional: false,
            } => {
                let ast::ExprKind::Number { value, .. } = &index.kind else {
                    return None;
                };
                if value.fract() != 0.0 || *value < 0.0 {
                    return None;
                }
                let (_, owner) = self.path_of(ctx, object)?;
                crate::typeops::tuple_elems(owner)?;
                let member = ast::Expr {
                    kind: ast::ExprKind::Member {
                        object: object.clone(),
                        property: ast::Ident {
                            name: (*value as u64).to_string(),
                            span: index.span,
                        },
                        optional: false,
                    },
                    span: e.span,
                };
                self.path_of(ctx, &member)
            }
            _ => None,
        }
    }

    /// Facts that hold when `cond` is true and when it is false.
    pub(crate) fn cond_facts(&mut self, ctx: &mut FnCtx, cond: &ast::Expr) -> (Facts, Facts) {
        use ast::ExprKind as E;
        // `(x = e)` tests `x` once assigned (`while ((m = re.exec(s)))`):
        // what was known of `x` before does not hold (`else if ((m = ...))`).
        let assigned = !std::ptr::eq(assigned_var(cond), cond);
        let cond = assigned_var(cond);
        if assigned {
            if let ast::ExprKind::Ident(id) = &cond.kind {
                match self.lookup(ctx, &id.name) {
                    Some(Binding::Local { id, .. }) => {
                        ctx.narrow.remove(&NKey::Local(id));
                    }
                    Some(Binding::Global { id, .. }) => {
                        ctx.narrow.remove(&NKey::Global(id));
                    }
                    _ => {}
                }
            }
        }
        match &cond.kind {
            E::Unary {
                op: ast::UnaryOp::Not,
                expr,
            } => {
                let (t, f) = self.cond_facts(ctx, expr);
                (f, t)
            }
            E::Logical {
                op: ast::LogicalOp::And,
                lhs,
                rhs,
            } => {
                let (t1, _) = self.cond_facts(ctx, lhs);
                let saved = ctx.narrow.clone();
                self.apply_facts(ctx, &t1);
                let (t2, _) = self.cond_facts(ctx, rhs);
                ctx.narrow = saved;
                (t1.into_iter().chain(t2).collect(), Vec::new())
            }
            E::Logical {
                op: ast::LogicalOp::Or,
                lhs,
                rhs,
            } => {
                let (t1, f1) = self.cond_facts(ctx, lhs);
                let saved = ctx.narrow.clone();
                self.apply_facts(ctx, &f1);
                let (t2, f2) = self.cond_facts(ctx, rhs);
                ctx.narrow = saved;
                // True: what either side gives a path (`k === "a" || k ===
                // "b"`: `"a" | "b"`), for paths both narrow.
                let t: Facts = t1
                    .iter()
                    .filter_map(|(k, a)| {
                        let (_, b) = t2.iter().rev().find(|(k2, _)| k2 == k)?;
                        Some((k.clone(), Ty::union([*a, *b])))
                    })
                    .collect();
                (t, f1.into_iter().chain(f2).collect())
            }
            E::Binary { op, lhs, rhs } if op.is_equality() => {
                let (lhs, rhs) = (assigned_var(lhs), assigned_var(rhs));
                let loose = op.strict() != *op;
                let eq = op.strict() == ast::BinaryOp::Eq;
                let facts = if let Some(lit) = nullish_literal(rhs) {
                    self.null_facts(ctx, lhs, lit, loose)
                } else if let Some(lit) = nullish_literal(lhs) {
                    self.null_facts(ctx, rhs, lit, loose)
                } else if let (
                    E::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                    E::Str(s),
                ) = (&lhs.kind, &rhs.kind)
                {
                    self.typeof_facts(ctx, expr, s)
                } else if let (
                    E::Str(s),
                    E::Unary {
                        op: ast::UnaryOp::TypeOf,
                        expr,
                    },
                ) = (&lhs.kind, &rhs.kind)
                {
                    self.typeof_facts(ctx, expr, s)
                } else {
                    let lit = match self.literal_facts(ctx, lhs, rhs) {
                        Some(f) => Some(f),
                        None => self.literal_facts(ctx, rhs, lhs),
                    };
                    let disc = match self.discriminant_facts(ctx, lhs, rhs) {
                        Some(f) => Some(f),
                        None => self.discriminant_facts(ctx, rhs, lhs),
                    };
                    match (lit, disc) {
                        // (`x.kind === "b"` on a member `x` left by
                        // narrowing: the field's facts and `x`'s.)
                        (Some(mut l), Some(d)) => {
                            l.0.extend(d.0);
                            l.1.extend(d.1);
                            l
                        }
                        (Some(f), None) | (None, Some(f)) => f,
                        (None, None) => Default::default(),
                    }
                };
                if eq {
                    facts
                } else {
                    (facts.1, facts.0)
                }
            }
            E::InstanceOf { expr, class } => {
                let Some((key, ty)) = self.path_of(ctx, expr) else {
                    return (Vec::new(), Vec::new());
                };
                let Some(Binding::Class(c)) = self.module_get(&class.name) else {
                    return (Vec::new(), Vec::new());
                };
                let class_ty = self.classes[c].ty;
                let matched: Vec<Ty> = ty
                    .members()
                    .into_iter()
                    .filter(|m| {
                        self.class_index(*m)
                            .is_some_and(|k| self.is_instance_of(k, c))
                    })
                    .collect();
                // (No instantiation of a generic class among the members:
                // never, as in TypeScript.)
                let t = if matched.is_empty()
                    && !self.classes[c].type_params.is_empty()
                    && !ty.is_dynamic()
                {
                    Ty::Never
                } else if matched.is_empty() {
                    class_ty
                } else {
                    Ty::union(matched.clone())
                };
                let f = ty.without(Ty::union(matched));
                (vec![(key.clone(), t)], vec![(key, f)])
            }
            // `"prop" in x` narrowing on union types.
            E::Binary {
                op: ast::BinaryOp::In,
                lhs,
                rhs,
            } => {
                let E::Str(prop) = &lhs.kind else {
                    return (Vec::new(), Vec::new());
                };
                let Some((key, ty)) = self.path_of(ctx, rhs) else {
                    return (Vec::new(), Vec::new());
                };
                // A class instance with a property its class does not
                // declare: `C & { prop: unknown }`, as in TypeScript.
                if !ty.is_union()
                    && self.class_index(ty).is_some()
                    && self.type_has_prop(ty, prop) == PropPresence::Never
                {
                    let (base, mut extra) = ty.ext_parts().unwrap_or((ty, Vec::new()));
                    extra.push((prop.clone(), Ty::Unknown));
                    return (vec![(key, Ty::ext(base, extra))], Vec::new());
                }
                if !ty.is_union() {
                    return (Vec::new(), Vec::new());
                }
                let members = ty.members();
                let mut matched = Vec::new();
                let mut unmatched = Vec::new();
                for m in members {
                    match self.type_has_prop(m, prop) {
                        PropPresence::Always => matched.push(m),
                        PropPresence::Maybe => {
                            matched.push(m);
                            unmatched.push(m);
                        }
                        PropPresence::Never => unmatched.push(m),
                    }
                }
                let t = if matched.is_empty() || matched.len() == ty.members().len() {
                    Vec::new()
                } else {
                    vec![(key.clone(), Ty::union(matched))]
                };
                let f = if unmatched.is_empty() || unmatched.len() == ty.members().len() {
                    Vec::new()
                } else {
                    vec![(key, Ty::union(unmatched))]
                };
                (t, f)
            }
            // Custom type predicate call (`isFoo(x)` -> `x is Foo`).
            E::Call {
                callee,
                type_args,
                args,
                ..
            } => {
                let Some(pred) =
                    self.resolve_call_predicate(ctx, callee, type_args, args, cond.span)
                else {
                    return (Vec::new(), Vec::new());
                };
                if pred.asserts {
                    return (Vec::new(), Vec::new());
                }
                // (A predicate type that does not resolve, as `__ArrayPart<T>`
                // for an `any` argument, narrows nothing: `any` stays.)
                let Some(pred_ty) = pred.target.filter(|t| *t != Ty::Error) else {
                    return (Vec::new(), Vec::new());
                };
                let target_expr = if pred.param_index == usize::MAX {
                    match &callee.kind {
                        E::Member { object, .. } => Some(object.as_ref()),
                        _ => None,
                    }
                } else {
                    args.get(pred.param_index)
                };
                let Some(arg) = target_expr else {
                    return (Vec::new(), Vec::new());
                };
                let Some((key, cur_ty)) = self.path_of(ctx, arg) else {
                    return (Vec::new(), Vec::new());
                };
                let t = vec![(key.clone(), pred_ty)];
                let f = if cur_ty.is_union() {
                    let rem = cur_ty.without(pred_ty);
                    if rem != Ty::Never && rem != cur_ty {
                        vec![(key, rem)]
                    } else {
                        Vec::new()
                    }
                } else if pred_ty == cur_ty && cur_ty != Ty::Unknown && cur_ty != Ty::Any {
                    // The whole type passes the test (in a generic
                    // instance): the false branch is unreachable.
                    vec![(key, Ty::Never)]
                } else {
                    Vec::new()
                };
                (t, f)
            }
            E::Chain(x) => {
                // `if (o?.p)`: the objects of the `?.` links are not `null`
                // / `undefined` (innermost first), and the chain is then
                // tested as a plain one (`o.p`), as in TypeScript.
                let mut plain = (**x).clone();
                let mut objects = Vec::new();
                let mut link = &mut plain;
                while let Some((object, flag)) = chain_link_mut(link) {
                    if let Some(f) = flag {
                        if *f {
                            *f = false;
                            objects.push(object.clone());
                        }
                    }
                    link = object;
                }
                // (Objects were cloned before the inner flags were
                // cleared: clear them in the clones too.)
                for o in &mut objects {
                    let mut l = o;
                    while let Some((object, flag)) = chain_link_mut(l) {
                        if let Some(f) = flag {
                            *f = false;
                        }
                        l = object;
                    }
                }
                let saved = ctx.narrow.clone();
                let mut facts = Vec::new();
                for o in objects.iter().rev() {
                    if let Some((key, ty)) = self.path_of(ctx, o) {
                        if ty.is_nullable() {
                            let f = vec![(key, ty.non_null())];
                            self.apply_facts(ctx, &f);
                            facts.extend(f);
                        }
                    }
                }
                let (t, _) = self.cond_facts(ctx, &plain);
                ctx.narrow = saved;
                facts.extend(t);
                (facts, Vec::new())
            }
            E::Ident(_)
            | E::Member { .. }
            | E::Index {
                optional: false, ..
            } => {
                // `const ok = x !== null && ...; if (ok)`: the facts of the
                // condition `ok` holds, for the `const` locals it narrows (as
                // TypeScript's aliased conditions, up to 5 deep).
                let mut aliased = (Vec::new(), Vec::new());
                if let E::Ident(id) = &cond.kind {
                    if let Some(Binding::Local {
                        id: l,
                        mutable: false,
                    }) = self.lookup(ctx, &id.name)
                    {
                        if let Some(init) = ctx.cond_aliases.get(&l).cloned() {
                            if self.alias_depth < 5 {
                                self.alias_depth += 1;
                                let (t, f) = self.cond_facts(ctx, &init);
                                self.alias_depth -= 1;
                                // (`const` locals, and others the function
                                // never assigns: parameters.)
                                let stable = |facts: Facts, ctx: &FnCtx| -> Facts {
                                    facts
                                        .into_iter()
                                        .filter(|(k, _)| match k {
                                            NKey::Local(x) => ctx.scopes.iter().any(|s| {
                                                s.iter().any(|(n, b)| match b {
                                                    Binding::Local { id, mutable } if id == x => {
                                                        !mutable
                                                            || ctx
                                                                .assigned_names
                                                                .as_ref()
                                                                .is_some_and(|a| {
                                                                    !a.contains(n)
                                                                        && !ctx
                                                                            .closure_assigned
                                                                            .contains(n)
                                                                })
                                                    }
                                                    _ => false,
                                                })
                                            }),
                                            _ => false,
                                        })
                                        .collect()
                                };
                                aliased = (stable(t, ctx), stable(f, ctx));
                            }
                        }
                    }
                }
                let (mut t, mut f) = self.cond_facts_path(ctx, cond);
                t.extend(aliased.0);
                f.extend(aliased.1);
                (t, f)
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    /// The facts of testing a path (`if (x)`, `if (x.done)`).
    fn cond_facts_path(&mut self, ctx: &mut FnCtx, cond: &ast::Expr) -> (Facts, Facts) {
        use ast::ExprKind as E;
        {
            {
                // `if (x.done)` / `if (!x.done)` on a boolean-discriminated
                // union.
                if let E::Member {
                    object,
                    property,
                    optional: false,
                } = &cond.kind
                {
                    if let Some((key, ty)) = self.path_of(ctx, object) {
                        if ty.is_union() {
                            let yes = self.discriminate(
                                ty,
                                &property.name,
                                &hir::Const::Bool(true),
                                true,
                            );
                            let no = self.discriminate(
                                ty,
                                &property.name,
                                &hir::Const::Bool(true),
                                false,
                            );
                            if yes.is_some() || no.is_some() {
                                return (
                                    yes.map(|t| vec![(key.clone(), t)]).unwrap_or_default(),
                                    no.map(|t| vec![(key, t)]).unwrap_or_default(),
                                );
                            }
                        }
                    }
                }
                let Some((key, ty)) = self.path_of(ctx, cond) else {
                    return (Vec::new(), Vec::new());
                };
                // (Literal members always falsy, `false`, `0`, `""`, are not
                // in the true branch; as in TypeScript.)
                let inner = ty.non_null().members();
                let falsy_lits: Vec<Ty> = inner
                    .iter()
                    .copied()
                    .filter(|m| m.literals().is_some_and(|(_, vs)| vs.iter().all(lit_falsy)))
                    .collect();
                if !ty.is_nullable() && falsy_lits.is_empty() {
                    return (Vec::new(), Vec::new());
                }
                let truthy = Ty::union(inner.iter().copied().filter(|m| !falsy_lits.contains(m)));
                let maybe_falsy = inner.iter().any(|m| {
                    is_falsy_able(*m)
                        || m.literals().is_some_and(|(_, vs)| {
                            vs.iter().any(lit_falsy) && !falsy_lits.contains(m)
                        })
                });
                let falsy = Ty::union(
                    ty.nullish_part()
                        .members()
                        .into_iter()
                        .filter(|m| m.is_nullish())
                        .chain(falsy_lits.iter().copied()),
                );
                (
                    vec![(key.clone(), truthy)],
                    if maybe_falsy {
                        Vec::new()
                    } else {
                        vec![(key, falsy)]
                    },
                )
            }
        }
    }

    /// Whether a single (non-union) type has property or method `prop`.
    pub(crate) fn type_has_prop(&mut self, ty: Ty, prop: &str) -> PropPresence {
        if ty.is_dynamic() || ty.dict_value().is_some() {
            return PropPresence::Maybe;
        }
        if let Some((_, extra)) = ty.ext_parts() {
            if let Some((_, t)) = extra.iter().find(|f| f.0 == prop) {
                return if t.has_member(Ty::Undefined) {
                    PropPresence::Maybe
                } else {
                    PropPresence::Always
                };
            }
        }
        if let Some(c) = self.class_index(ty) {
            if self.classes[c].field(prop).is_some()
                || self.classes[c].method(prop).is_some()
                || self.classes[c]
                    .method(&crate::accessor::getter(prop))
                    .is_some()
                || self.classes[c]
                    .method(&crate::accessor::setter(prop))
                    .is_some()
                || self.classes[c]
                    .generic_methods
                    .iter()
                    .any(|g| g.name == prop)
            {
                return PropPresence::Always;
            }
            return PropPresence::Never;
        }
        if let Some(m) = self.members_of(ty) {
            let (g, s) = (crate::accessor::getter(prop), crate::accessor::setter(prop));
            if m.methods
                .iter()
                .any(|f| f.0 == prop || f.0 == g || f.0 == s)
                || m.generic.iter().any(|f| f.0 == prop)
            {
                return PropPresence::Always;
            }
            if let Some((_, fty, _)) = m.fields.iter().find(|f| f.0 == prop) {
                // Optional fields (`x?: T`) still have a slot on struct shapes,
                // while in narrowing they may be treated as always present on
                // that member unless nullable.
                let _ = fty;
                return PropPresence::Always;
            }
            return PropPresence::Never;
        }
        PropPresence::Never
    }

    /// The type predicate `x is T` TypeScript (5.5) infers for `lam`, of
    /// parameter types `params`: without a return type, its value one
    /// expression (`(r) => r.name === "demo"`) true exactly when parameter
    /// `x` is a `T` (narrowed to `T` when true and to the rest of its type
    /// when false). The parameter's index and `T`.
    pub(crate) fn inferred_predicate(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        params: &[Ty],
    ) -> Option<(usize, Ty)> {
        if lam.ret.is_some() || lam.is_async || lam.is_generator {
            return None;
        }
        let body = match &lam.body {
            ast::LambdaBody::Expr(e) => &**e,
            ast::LambdaBody::Block(b) => match &b.stmts[..] {
                [ast::Stmt {
                    kind: ast::StmtKind::Return(Some(e)),
                    ..
                }] => e,
                _ => return None,
            },
        };
        for (i, p) in lam.params.iter().enumerate() {
            let Some(&pt) = params.get(i) else {
                break;
            };
            if p.rest || p.pattern.is_some() || p.default.is_some() || p.optional || pt == Ty::Error
            {
                continue;
            }
            let name = p.name.clone();
            let mut found = None;
            self.probe(ctx, None, |this, ctx| {
                ctx.scopes.push(HashMap::default());
                let local = ctx.add_local(&name.name, pt);
                this.declare_local(
                    ctx,
                    &name,
                    Binding::Local {
                        id: local,
                        mutable: false,
                    },
                );
                let (t, f) = this.cond_facts(ctx, body);
                let of = |facts: &Facts| {
                    facts
                        .iter()
                        .find(|(k, _)| *k == NKey::Local(local))
                        .map(|(_, t)| *t)
                };
                if let (Some(yes), Some(no)) = (of(&t), of(&f)) {
                    // (Exactly: the rest when false.)
                    let all = pt.members();
                    let (ym, nm) = (yes.members(), no.members());
                    let exact = yes != pt
                        && yes != Ty::Never
                        && ym.iter().all(|m| all.contains(m))
                        && all.iter().all(|m| ym.contains(m) != nm.contains(m));
                    if exact {
                        found = Some(yes);
                    }
                }
                ctx.scopes.pop();
            });
            if let Some(t) = found {
                return Some((i, t));
            }
        }
        None
    }

    /// Resolves a `TypeExpr::Predicate` return type against `params`.
    pub(crate) fn resolve_predicate(
        &mut self,
        params: &[ast::Param],
        ret: Option<&ast::TypeExpr>,
    ) -> Option<crate::ResolvedPredicate> {
        let Some(ast::TypeExpr::Predicate(p)) = ret else {
            return None;
        };
        let param_index = if p.param.name == "this" {
            usize::MAX
        } else if let Some(idx) = params.iter().position(|q| q.name.name == p.param.name) {
            idx
        } else {
            self.error(
                codes::TYPE_MISMATCH,
                format!(
                    "type predicate parameter `{}` does not match any parameter of this function",
                    p.param.name
                ),
                p.param.span,
            );
            return None;
        };
        let target = p.ty.as_ref().map(|t| self.resolve_type(t));
        Some(crate::ResolvedPredicate {
            param_index,
            target,
            asserts: p.asserts,
        })
    }

    /// Looks up a resolved type predicate for a call `callee<type_args>(args)`.
    pub(crate) fn resolve_call_predicate(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> Option<crate::ResolvedPredicate> {
        match &callee.kind {
            ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name)? {
                Binding::Func(fid) => {
                    if !self.funcs[fid.0 as usize].type_params.is_empty() {
                        let crate::FuncSource::Function(item) = self.funcs[fid.0 as usize].source
                        else {
                            return None;
                        };
                        let ast::Item::Function(decl) = &self.module.items[item] else {
                            return None;
                        };
                        if !matches!(decl.ret, Some(ast::TypeExpr::Predicate(_))) {
                            return None;
                        }
                        let sig = crate::generics::GenericSig {
                            type_params: &decl.type_params,
                            params: &decl.params,
                            ret: decl.ret.as_ref(),
                            outer: Vec::new(),
                            ns: self.item_ns(item),
                        };
                        let (inst, _) = self.speculate(|c| {
                            c.infer_call(ctx, &sig, type_args, args, span)
                                .and_then(|(tys, _)| c.instantiate_fn(fid, tys, span))
                        });
                        return inst.and_then(|f| self.predicates.get(&f).cloned());
                    }
                    self.predicates.get(&fid).cloned()
                }
                Binding::Local { id, .. } => ctx.local_predicates.get(&id).cloned(),
                Binding::Global { id, .. } => self.global_predicates.get(&id).cloned(),
                _ => None,
            },
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                // A function of a namespace (`Array.isArray`).
                if let ast::ExprKind::Ident(ns) = &object.kind {
                    let dotted = format!("{}.{}", ns.name, property.name);
                    if let Some(Binding::Func(_)) = self.resolve_name(ctx, &dotted) {
                        let e = ast::Expr {
                            kind: ast::ExprKind::Ident(ast::Ident {
                                name: dotted,
                                span: callee.span,
                            }),
                            span: callee.span,
                        };
                        return self.resolve_call_predicate(ctx, &e, type_args, args, span);
                    }
                }
                if let ast::ExprKind::Ident(cls_id) = &object.kind {
                    if let Some(Binding::Class(c)) = self.lookup(ctx, &cls_id.name) {
                        if let Some(crate::class::StaticMember::Method { func, .. }) =
                            self.classes[c].statics.get(&property.name).copied()
                        {
                            return self.predicates.get(&func).cloned();
                        }
                    }
                }
                let (obj_ty, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
                if let Some(c) = self.class_index(obj_ty) {
                    if let Some(m) = self.classes[c].method(&property.name) {
                        let func = m.func;
                        return self.predicates.get(&func).cloned();
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// Applies narrowing facts after a statement call to an `asserts` function.
    pub(crate) fn apply_assertion_call(
        &mut self,
        ctx: &mut FnCtx,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) {
        let Some(pred) = self.resolve_call_predicate(ctx, callee, type_args, args, span) else {
            return;
        };
        if !pred.asserts {
            return;
        }
        let target_expr = if pred.param_index == usize::MAX {
            match &callee.kind {
                ast::ExprKind::Member { object, .. } => Some(object.as_ref()),
                _ => None,
            }
        } else {
            args.get(pred.param_index)
        };
        let Some(arg) = target_expr else {
            return;
        };
        match pred.target {
            Some(Ty::Error) => {}
            Some(pred_ty) => {
                if let Some((key, _)) = self.path_of(ctx, arg) {
                    self.apply_facts(ctx, &vec![(key, pred_ty)]);
                }
            }
            None => {
                let (then_facts, _) = self.cond_facts(ctx, arg);
                self.apply_facts(ctx, &then_facts);
            }
        }
    }

    /// A literal (or enum member) used as a discriminant value.
    pub(crate) fn const_of(&mut self, ctx: &mut FnCtx, e: &ast::Expr) -> Option<hir::Const> {
        match &e.kind {
            ast::ExprKind::Str(s) => Some(hir::Const::Str(s.clone())),
            ast::ExprKind::Number { value, .. } => Some(hir::Const::F64(*value)),
            ast::ExprKind::Bool(b) => Some(hir::Const::Bool(*b)),
            ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name)? {
                Binding::Local {
                    id: l,
                    mutable: false,
                } => ctx.const_locals.get(&l).cloned(),
                Binding::Global {
                    id: g,
                    mutable: false,
                } => self.const_globals.get(&g).cloned(),
                _ => None,
            },
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => {
                let ast::ExprKind::Ident(id) = &object.kind else {
                    return None;
                };
                let Some(Binding::Enum(i)) = self.lookup(ctx, &id.name) else {
                    return None;
                };
                self.enums[i]
                    .members
                    .iter()
                    .find(|m| m.0 == property.name)
                    .map(|m| m.1.clone())
            }
            _ => None,
        }
    }

    /// `x === "up"` where `x` has literal types (`"up" | "down"`): the
    /// facts when equal and when not.
    pub(crate) fn literal_facts(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<(Facts, Facts)> {
        let lit = match self.const_of(ctx, value)? {
            hir::Const::Str(s) => hir::Lit::Str(s),
            hir::Const::F64(x) => hir::Lit::num(x),
            hir::Const::Bool(b) => hir::Lit::Bool(b),
            _ => return None,
        };
        let (key, ty) = self.path_of(ctx, e)?;
        let base = lit.base();
        let members = ty.members();
        let one = Ty::lit(lit.clone());
        let Some(set) = members
            .iter()
            .find_map(|m| m.literals().filter(|(b, _)| *b == base))
        else {
            // `s === "linux"` on a `string`: the literal when equal (as in
            // TypeScript); unchanged otherwise.
            return members
                .contains(&base)
                .then(|| (vec![(key.clone(), one)], vec![(key, ty)]));
        };
        let yes = if set.1.contains(&lit) { one } else { Ty::Never };
        let no = without_lits(ty, &[lit]);
        Some((vec![(key.clone(), yes)], vec![(key, no)]))
    }

    /// `x.kind === "circle"` on a discriminated union `x`: the facts when
    /// equal and when not.
    pub(crate) fn discriminant_facts(
        &mut self,
        ctx: &mut FnCtx,
        member: &ast::Expr,
        value: &ast::Expr,
    ) -> Option<(Facts, Facts)> {
        // (`x?.kind === "a"`: `x` is not null when equal, as in TypeScript.)
        let (object, property, chained) = match &member.kind {
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => (object, property, false),
            ast::ExprKind::Chain(inner) => match &inner.kind {
                ast::ExprKind::Member {
                    object,
                    property,
                    optional: true,
                } => (object, property, true),
                _ => return None,
            },
            _ => return None,
        };
        let c = self.const_of(ctx, value)?;
        if chained && matches!(c, hir::Const::Null | hir::Const::Undefined) {
            return None;
        }
        let (key, ty) = self.path_of(ctx, object)?;
        let nullish = ty.nullish_part();
        let ty = if chained { ty.non_null() } else { ty };
        if !ty.is_union() {
            // (Equal: not null. Unequal for the one value a member left by
            // narrowing has: `never`.)
            let no = match self.discriminate_out(ty, &property.name, &c) {
                Some(Ty::Never) if !chained => vec![(key.clone(), Ty::Never)],
                _ => Vec::new(),
            };
            let yes = if chained && ty != Ty::Never {
                vec![(key, ty)]
            } else {
                Vec::new()
            };
            return (!yes.is_empty() || !no.is_empty()).then_some((yes, no));
        }
        let yes = self.discriminate(ty, &property.name, &c, true);
        let no = self.discriminate(ty, &property.name, &c, false).map(|t| {
            if chained {
                Ty::union([t, nullish])
            } else {
                t
            }
        });
        if yes.is_none() && no.is_none() {
            return None;
        }
        Some((
            yes.map(|t| vec![(key.clone(), t)]).unwrap_or_default(),
            no.map(|t| vec![(key, t)]).unwrap_or_default(),
        ))
    }

    /// The facts of `e === lit` (`e == lit` when `loose`), where `lit` is
    /// `null` or `undefined`.
    fn null_facts(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        lit: Ty,
        loose: bool,
    ) -> (Facts, Facts) {
        let Some((key, ty)) = self.path_of(ctx, e) else {
            return (Vec::new(), Vec::new());
        };
        let matched = match (loose, ty.is_dynamic()) {
            (true, true) => Ty::union([Ty::Null, Ty::Undefined]),
            (true, false) => ty.nullish_part(),
            (false, true) => lit,
            (false, false) => ty
                .members()
                .into_iter()
                .find(|m| *m == lit)
                .unwrap_or(Ty::Never),
        };
        if matched == Ty::Never {
            return (Vec::new(), Vec::new());
        }
        (
            vec![(key.clone(), matched)],
            vec![(key, ty.without(matched))],
        )
    }

    fn typeof_facts(&mut self, ctx: &mut FnCtx, e: &ast::Expr, tag: &str) -> (Facts, Facts) {
        let Some((key, ty)) = self.path_of(ctx, e) else {
            return (Vec::new(), Vec::new());
        };
        if ty.is_dynamic() {
            let t = match tag {
                "number" => Ty::F64,
                "string" => Ty::Str,
                "boolean" => Ty::Bool,
                _ => return (Vec::new(), Vec::new()),
            };
            return (vec![(key, t)], Vec::new());
        }
        if tag == "string" && self.holds_strings(ty) {
            // An interface value that may be a string.
            return (vec![(key, Ty::Str)], Vec::new());
        }
        let matched: Vec<Ty> = ty
            .members()
            .into_iter()
            .filter(|m| self.typeof_tag_of(*m) == tag)
            .collect();
        if matched.is_empty() {
            // No member has this tag: the value is `never` there (as in
            // TypeScript; e.g. `typeof x === "number"` in an instance of a
            // generic function with `x: string`).
            return (vec![(key, Ty::Never)], Vec::new());
        }
        let t = Ty::union(matched.clone());
        let f = ty.without(t);
        (vec![(key.clone(), t)], vec![(key, f)])
    }

    // ----- expressions -----

    /// Whether values of interface type `t` may be strings (which
    /// implement interfaces with the methods of their prototype).
    pub(crate) fn holds_strings(&mut self, t: Ty) -> bool {
        t.is_structural() && self.structural_mismatch(Ty::Str, t) == Some(None)
    }

    /// `typeof` tag for a non-union type (including constructor types, which
    /// are `"function"` in JavaScript).
    pub(crate) fn typeof_tag_of(&self, t: Ty) -> &'static str {
        if self.is_ctor_type(t) {
            return "function";
        }
        // The prelude's classes for the `bigint` and `symbol` primitives.
        if self.is_bigint(t) {
            return "bigint";
        }
        if matches!(self.prelude_get("__symbol").as_ref(),
            Some(Binding::Class(c)) if self.classes[*c].ty == t)
        {
            return "symbol";
        }
        // A function with properties.
        if self
            .class_index(t)
            .is_some_and(|c| self.classes[c].field(ast::CALL_MEMBER).is_some())
        {
            return "function";
        }
        typeof_tag(t)
    }

    /// `other op lit` (or `lit op other`), where `op` is an equality
    /// operator and `lit` the type of a `null` or `undefined` literal.
    pub(crate) fn nullish_compare(
        &mut self,
        ctx: &mut FnCtx,
        other: &ast::Expr,
        lit: Ty,
        op: ast::BinaryOp,
        span: Span,
    ) -> hir::Expr {
        let x = self.check_maybe_missing(ctx, other, None);
        if x.ty == Ty::Error {
            return crate::expr::error_expr(span);
        }
        let loose = op.strict() != op;
        let equal = op.strict() == ast::BinaryOp::Eq;
        let matches = |t: Ty| if loose { t.is_nullish() } else { t == lit };
        // (A slot of a type without `null` / `undefined` may still hold
        // them: tested at run time too.)
        if x.ty.is_dynamic() || x.ty.holds_missing() || x.ty.members().into_iter().any(matches) {
            let test = match (loose, lit) {
                (true, _) => TypeTest::Nullish,
                (false, Ty::Null) => TypeTest::Null,
                _ => TypeTest::Undefined,
            };
            return self.null_compare(x, test, equal, span);
        }
        // Decided by the type (TypeScript allows the comparison): a `void`
        // result is `undefined`, integers are never null or undefined.
        let result = (x.ty == Ty::Void && matches(Ty::Undefined)) == equal;
        mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Expr(x)],
                value: Box::new(mk(
                    ExprKind::Const(hir::Const::Bool(result)),
                    Ty::Bool,
                    span,
                )),
            },
            Ty::Bool,
            span,
        )
    }

    /// `x === null` (`test` is `Null`), `x === undefined` (`Undefined`) or
    /// `x == null` (`Nullish`), negated when `!equal`, on a reference.
    pub(crate) fn null_compare(
        &mut self,
        e: hir::Expr,
        test: TypeTest,
        equal: bool,
        span: Span,
    ) -> hir::Expr {
        let test = mk(
            ExprKind::TypeTest {
                expr: Box::new(e),
                test,
            },
            Ty::Bool,
            span,
        );
        if equal {
            test
        } else {
            mk(
                ExprKind::Unary {
                    op: hir::UnOp::Not,
                    expr: Box::new(test),
                },
                Ty::Bool,
                span,
            )
        }
    }

    /// `typeof e` as a string.
    pub(crate) fn type_of(&mut self, e: hir::Expr, span: Span) -> hir::Expr {
        let symbol = matches!(self.prelude_get("__symbol").as_ref(),
            Some(Binding::Class(c)) if self.classes[*c].ty == e.ty);
        if self.is_bigint(e.ty) || symbol {
            let tag = if symbol { "symbol" } else { "bigint" };
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(e)],
                    value: Box::new(mk(
                        ExprKind::Const(hir::Const::Str(tag.into())),
                        Ty::Str,
                        span,
                    )),
                },
                Ty::Str,
                span,
            );
        }
        // (A slot may hold `undefined` / `null` whatever its type.)
        if e.ty.is_union() || e.ty.is_dynamic() || e.ty.holds_missing() || self.holds_strings(e.ty)
        {
            return mk(ExprKind::TypeOf(Box::new(e)), Ty::Str, span);
        }
        let tag = self.typeof_tag_of(e.ty).to_string();
        // Evaluate the operand for its side effects, then the constant.
        mk(
            ExprKind::Seq {
                stmts: vec![hir::Stmt::Expr(e)],
                value: Box::new(mk(ExprKind::Const(hir::Const::Str(tag)), Ty::Str, span)),
            },
            Ty::Str,
            span,
        )
    }

    /// Stores `e` in a fresh hidden local and returns a reader for it.
    pub(crate) fn temp(
        &mut self,
        ctx: &mut FnCtx,
        e: hir::Expr,
        stmts: &mut Vec<hir::Stmt>,
    ) -> hir::Expr {
        let ty = e.ty;
        let span = e.span;
        let local = ctx.add_local("<tmp>", ty);
        stmts.push(hir::Stmt::Let { local, init: e });
        mk(ExprKind::Load(Place::Local(local)), ty, span)
    }

    /// `lhs ?? rhs`
    pub(crate) fn coalesce(
        &mut self,
        ctx: &mut FnCtx,
        lhs: &ast::Expr,
        rhs: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (A literal type of the left operand is kept where one is
        // expected.)
        self.keep_literals = crate::expr::wants_literal(expected);
        let l = self.check_maybe_missing(ctx, lhs, None);
        self.keep_literals = false;
        if l.ty == Ty::Error {
            return crate::expr::error_expr(span);
        }
        if !l.ty.is_nullable() && !l.ty.holds_missing() {
            // Never null: the right-hand side is not evaluated (checked as a
            // value of the left side's type: `(a[i] ??= []).push(x)`).
            self.check_expr(ctx, rhs, expected.or(Some(l.ty)));
            return l;
        }
        let inner = l.ty.non_null();
        if inner == Ty::Never {
            // Always `null` / `undefined` (e.g. narrowed by an assignment):
            // the right-hand side.
            let r = self.check_expr(ctx, rhs, expected);
            let ty = r.ty;
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(l)],
                    value: Box::new(r),
                },
                ty,
                span,
            );
        }
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, l, &mut stmts);
        // (A literal default for a union of literals keeps its literal type:
        // `tone ?? "faint"`, as in TypeScript.)
        self.keep_literals = crate::expr::wants_literal(Some(inner));
        // (An object literal not of the left side's type, `m ?? { control:
        // false }` for `Modifiers | undefined` without `altGraph`: its own,
        // the result their union, as TypeScript gives it no contextual type
        // but the whole expression's.)
        let own = expected.is_none() && matches!(rhs.kind, ast::ExprKind::Object(_)) && {
            let keep = self.keep_literals;
            let (_, d) = self.speculate(|c| c.check_expr(ctx, rhs, Some(inner)));
            self.keep_literals = keep;
            d.has_errors()
        };
        let r = if own {
            self.check_expr(ctx, rhs, None)
        } else {
            self.check_expr(ctx, rhs, expected.or(Some(inner)))
        };
        let present = self.narrow_expr(tmp.clone(), inner);
        // Both converting to the expected type: of that type (literal
        // types kept, `s?.d ?? t.d` for `"a" | "b" | undefined`).
        let to_expected = expected.filter(|&t| {
            t != Ty::Error
                && !t.is_dynamic()
                && self.can_coerce_to(present.ty, t)
                && self.can_coerce_to(r.ty, t)
        });
        let (a, b, ty) = match to_expected {
            Some(t) if present.ty != r.ty => (self.coerce(present, t), self.coerce(r, t), t),
            _ => match self.unify_branches(present, r, span) {
                Some(v) => v,
                None => return crate::expr::error_expr(span),
            },
        };
        let test = self.null_compare(tmp, TypeTest::Nullish, true, span);
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(b),
                        else_: Box::new(a),
                    },
                    ty,
                    span,
                )),
            },
            ty,
            span,
        )
    }

    /// Brings the two branches of a conditional to a common type, forming
    /// a union when they differ.
    pub(crate) fn unify_branches(
        &mut self,
        a: hir::Expr,
        b: hir::Expr,
        span: Span,
    ) -> Option<(hir::Expr, hir::Expr, Ty)> {
        let (at, bt) = (a.ty, b.ty);
        match self.unify(a.clone(), b.clone()) {
            Ok(v) => Some(v),
            Err(_) if at.is_value() && bt.is_value() => {
                let u = Ty::union([at, bt]);
                if u == Ty::Unknown || u == Ty::Any {
                    let (a, b) = (self.coerce(a, u), self.coerce(b, u));
                    return Some((a, b, u));
                }
                match (self.coerce_to_union(a, u), self.coerce_to_union(b, u)) {
                    (Ok(a), Ok(b)) => Some((a, b, u)),
                    _ => {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!("the branches have different types: `{at}` and `{bt}`"),
                            span,
                        );
                        None
                    }
                }
            }
            Err(_) => {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("the branches have different types: `{at}` and `{bt}`"),
                    span,
                );
                None
            }
        }
    }

    /// An optional chain `e` (see `ast::ExprKind::Chain`). The innermost
    /// `?.` link's object is evaluated first; when it is `null` or
    /// `undefined` the whole chain is `undefined`, otherwise the rest of the
    /// chain is evaluated with that link's object replaced by the value.
    /// `maybe_missing`: the chain is checked as by `check_maybe_missing`.
    pub(crate) fn optional_chain(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        expected: Option<Ty>,
        maybe_missing: bool,
    ) -> hir::Expr {
        let Some(depth) = innermost_optional(e) else {
            // (The end of the chain keeps a literal type as the whole.)
            self.keep_literals = self.literal_ctx;
            return if maybe_missing {
                self.check_maybe_missing(ctx, e, expected)
            } else {
                self.check_expr(ctx, e, expected)
            };
        };
        let mut link = e;
        for _ in 0..depth {
            link = chain_link(link).expect("chain link").0;
        }
        let subject = chain_link(link).expect("optional link").0;
        let obj = self.check_maybe_missing(ctx, subject, None);
        if obj.ty == Ty::Error {
            return crate::expr::error_expr(e.span);
        }
        let span = e.span;
        if obj.ty.is_nullish() {
            // Always `null` / `undefined` (e.g. narrowed by an assignment):
            // the rest of the chain is never evaluated.
            return mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(obj)],
                    value: Box::new(mk(
                        ExprKind::Const(hir::Const::Undefined),
                        Ty::Undefined,
                        span,
                    )),
                },
                Ty::Undefined,
                span,
            );
        }
        self.optional_access(ctx, obj, span, |this, ctx, present| {
            let mut stmts = Vec::new();
            let name = this.bind_temp(ctx, present, &mut stmts);
            let mut rest = e.clone();
            let mut link = &mut rest;
            for _ in 0..depth {
                link = chain_link_mut(link).expect("chain link").0;
            }
            let (subject, optional) = chain_link_mut(link).expect("optional link");
            *subject = name;
            *optional.expect("optional link") = false;
            // (After `?.`, `undefined` is a result: a missing dictionary
            // entry or element at the end gives it as in TypeScript.)
            // (The rest has the expected type without `undefined`: `nodes?.
            // map(...)` for `N[] | undefined` maps to `N`, as TypeScript's
            // contextual type of the chain.)
            let rest_expected = expected
                .map(|t| t.flat().non_null())
                .filter(|t| *t != Ty::Never && !t.is_dynamic());
            let value = this.optional_chain(ctx, &rest, rest_expected, true);
            let ty = value.ty;
            mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                ty,
                span,
            )
        })
    }

    /// Optional chaining: evaluates `object`, and if it is `null` or
    /// `undefined` the result is `undefined`; otherwise `access` builds the
    /// result from the non-null object.
    pub(crate) fn optional_access(
        &mut self,
        ctx: &mut FnCtx,
        object: hir::Expr,
        span: Span,
        access: impl FnOnce(&mut Self, &mut FnCtx, hir::Expr) -> hir::Expr,
    ) -> hir::Expr {
        // (A slot of a type without `null` / `undefined` may still hold
        // them: the chain short-circuits then too, to `undefined` in the
        // representation of the result, whose type stays as TypeScript's.)
        let nullable = object.ty.is_nullable();
        if !nullable && !object.ty.holds_missing() {
            return access(self, ctx, object);
        }
        let inner = object.ty.non_null();
        let mut stmts = Vec::new();
        let tmp = self.temp(ctx, object, &mut stmts);
        let present = self.narrow_expr(tmp.clone(), inner);
        let mut value = access(self, ctx, present);
        if value.ty == Ty::Error {
            return value;
        }
        if !nullable && value.ty.is_integer() && value.ty.widens_to(Ty::F64) {
            // (An integer result such as `s.length` is a `number`, which
            // can be `undefined`.)
            value = self.coerce(value, Ty::F64);
        }
        let result_ty = if value.ty == Ty::Void {
            Ty::Void
        } else if nullable {
            Ty::union([value.ty, Ty::Undefined])
        } else if value.ty.holds_missing() {
            value.ty
        } else {
            // (An integer result cannot be `undefined`.)
            let ty = value.ty;
            return mk(
                ExprKind::Seq {
                    stmts,
                    value: Box::new(value),
                },
                ty,
                span,
            );
        };
        let value = if result_ty == Ty::Void || !nullable {
            value
        } else {
            match self.coerce_to_union(value, result_ty) {
                Ok(v) => v,
                Err(v) => v,
            }
        };
        let null = if result_ty == Ty::Void {
            mk(
                ExprKind::Seq {
                    stmts: Vec::new(),
                    value: Box::new(mk(ExprKind::Const(hir::Const::Bool(false)), Ty::Bool, span)),
                },
                Ty::Void,
                span,
            )
        } else if nullable {
            mk(ExprKind::Const(hir::Const::Undefined), result_ty, span)
        } else {
            let undefined = mk(
                ExprKind::Const(hir::Const::Undefined),
                Ty::union([result_ty, Ty::Undefined]),
                span,
            );
            self.narrow_expr(undefined, result_ty)
        };
        let test = self.null_compare(tmp, TypeTest::Nullish, true, span);
        mk(
            ExprKind::Seq {
                stmts,
                value: Box::new(mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(null),
                        else_: Box::new(value),
                    },
                    result_ty,
                    span,
                )),
            },
            result_ty,
            span,
        )
    }
}

/// Names (locals) and field names assigned anywhere in `stmts`.
pub(crate) fn assigned_paths(stmts: &[ast::Stmt]) -> (HashSet<String>, HashSet<String>) {
    let mut locals = HashSet::default();
    let mut fields = HashSet::default();
    fn target(t: &ast::Expr, locals: &mut HashSet<String>, fields: &mut HashSet<String>) {
        match &t.kind {
            ast::ExprKind::Ident(id) => {
                locals.insert(id.name.clone());
            }
            ast::ExprKind::Member { property, .. } => {
                fields.insert(property.name.clone());
            }
            _ => {}
        }
    }
    fn expr(e: &ast::Expr, l: &mut HashSet<String>, f: &mut HashSet<String>) {
        use ast::ExprKind as E;
        match &e.kind {
            E::Assign {
                target: t, value, ..
            } => {
                target(t, l, f);
                expr(value, l, f);
            }
            E::Update { target: t, .. } => target(t, l, f),
            E::Template { exprs, .. } => exprs.iter().for_each(|x| expr(x, l, f)),
            E::Unary { expr: x, .. }
            | E::NonNull(x)
            | E::Chain(x)
            | E::As { expr: x, .. }
            | E::Satisfies { expr: x, .. }
            | E::ConstAssert(x)
            | E::Jsx(x, _) => expr(x, l, f),
            E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => {
                expr(lhs, l, f);
                expr(rhs, l, f);
            }
            E::Call { callee, args, .. } | E::NewExpr { callee, args, .. } => {
                expr(callee, l, f);
                args.iter().for_each(|x| expr(x, l, f));
            }
            E::InstanceOfExpr { expr: x, rhs } => {
                expr(x, l, f);
                expr(rhs, l, f);
            }
            E::Cond { cond, then, else_ } => {
                expr(cond, l, f);
                expr(then, l, f);
                expr(else_, l, f);
            }
            E::Member { object, .. } => expr(object, l, f),
            E::Index { object, index, .. } => {
                expr(object, l, f);
                expr(index, l, f);
            }
            E::Array(items) => items.iter().for_each(|x| expr(x, l, f)),
            E::Object(props) => props.iter().for_each(|(_, x)| expr(x, l, f)),
            E::ObjectComputed(entries) => {
                for entry in entries {
                    match entry {
                        ast::ObjEntry::Named(_, v) | ast::ObjEntry::Spread(v) => expr(v, l, f),
                        ast::ObjEntry::Computed(k, v) => {
                            expr(k, l, f);
                            expr(v, l, f);
                        }
                    }
                }
            }
            E::Mapped { source, value, .. } => {
                expr(source, l, f);
                expr(value, l, f);
            }
            E::New { args, .. } => args.iter().for_each(|x| expr(x, l, f)),
            E::InstanceOf { expr: x, .. } | E::Spread(x) | E::Instantiation { expr: x, .. } => {
                expr(x, l, f)
            }
            E::Comma(items) => items.iter().for_each(|x| expr(x, l, f)),
            E::AssignPattern { pattern, value } => {
                expr(value, l, f);
                pattern_targets(pattern, &mut |t| target(t, l, f));
            }
            _ => {}
        }
    }
    fn pattern_targets(p: &ast::Pattern, on: &mut dyn FnMut(&ast::Expr)) {
        match p {
            ast::Pattern::Target(t) => on(t),
            ast::Pattern::Array { elems, rest, .. } => {
                for el in elems.iter().flatten() {
                    pattern_targets(&el.pattern, on);
                }
                if let Some(r) = rest {
                    pattern_targets(r, on);
                }
            }
            ast::Pattern::Object { props, rest, .. } => {
                for (_, el) in props {
                    pattern_targets(&el.pattern, on);
                }
                if let Some(r) = rest {
                    pattern_targets(r, on);
                }
            }
        }
    }
    fn stmt(s: &ast::Stmt, l: &mut HashSet<String>, f: &mut HashSet<String>) {
        use ast::StmtKind as S;
        match &s.kind {
            S::Let { init: Some(e), .. } | S::Expr(e) | S::Return(Some(e)) => expr(e, l, f),
            S::If { cond, then, else_ } => {
                expr(cond, l, f);
                stmt(then, l, f);
                if let Some(e) = else_ {
                    stmt(e, l, f);
                }
            }
            S::While { cond, body } | S::DoWhile { body, cond } => {
                expr(cond, l, f);
                stmt(body, l, f);
            }
            S::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(i) = init {
                    stmt(i, l, f);
                }
                if let Some(c) = cond {
                    expr(c, l, f);
                }
                if let Some(u) = update {
                    expr(u, l, f);
                }
                stmt(body, l, f);
            }
            S::ForOf { iterable, body, .. } => {
                expr(iterable, l, f);
                stmt(body, l, f);
            }
            S::ForIn { object, body, .. } => {
                expr(object, l, f);
                stmt(body, l, f);
            }
            S::LetPattern { init, .. } => expr(init, l, f),
            S::Switch { disc, cases } => {
                expr(disc, l, f);
                for c in cases {
                    if let Some(t) = &c.test {
                        expr(t, l, f);
                    }
                    c.body.iter().for_each(|x| stmt(x, l, f));
                }
            }
            S::Block(b) => b.stmts.iter().for_each(|x| stmt(x, l, f)),
            S::Labeled { body, .. } => stmt(body, l, f),
            S::Throw(e) => expr(e, l, f),
            S::Try {
                body,
                catch,
                finally,
            } => {
                body.stmts.iter().for_each(|x| stmt(x, l, f));
                if let Some(c) = catch {
                    c.body.stmts.iter().for_each(|x| stmt(x, l, f));
                }
                if let Some(b) = finally {
                    b.stmts.iter().for_each(|x| stmt(x, l, f));
                }
            }
            _ => {}
        }
    }
    for s in stmts {
        stmt(s, &mut locals, &mut fields);
    }
    (locals, fields)
}

/// The type of a `null` or `undefined` literal.
/// `ty` without the literal values `lits` (`never` when nothing is left).
pub(crate) fn without_lits(ty: Ty, lits: &[hir::Lit]) -> Ty {
    let kept: Vec<Ty> = ty
        .members()
        .into_iter()
        .filter_map(|m| match m.literals() {
            Some((base, values)) => {
                let rest: Vec<hir::Lit> =
                    values.into_iter().filter(|l| !lits.contains(l)).collect();
                (!rest.is_empty()).then(|| Ty::literal(base, rest))
            }
            None => Some(m),
        })
        .collect();
    if kept.is_empty() {
        Ty::Never
    } else {
        Ty::union(kept)
    }
}

pub(crate) fn nullish_literal(e: &ast::Expr) -> Option<Ty> {
    match &e.kind {
        ast::ExprKind::Null => Some(Ty::Null),
        ast::ExprKind::Ident(id) if id.name == "undefined" => Some(Ty::Undefined),
        _ => None,
    }
}

/// Whether a literal value is falsy (`false`, `0`, `""`).
pub(crate) fn lit_falsy(v: &hir::Lit) -> bool {
    match v {
        hir::Lit::Bool(b) => !b,
        hir::Lit::Num(bits) => {
            let x = f64::from_bits(*bits);
            x == 0.0 || x.is_nan()
        }
        hir::Lit::Str(s) => s.is_empty(),
    }
}

/// Whether a value of this type can be falsy besides being null.
fn is_falsy_able(t: Ty) -> bool {
    t.is_numeric() || t == Ty::Bool || t == Ty::Str || t.is_dynamic()
}

/// The result of `typeof` for a value of a (non-union) type.
pub(crate) fn typeof_tag(t: Ty) -> &'static str {
    // (A literal type: as its base, `"a"` is a string.)
    if let Some((base, _)) = t.literals() {
        return typeof_tag(base);
    }
    if t.is_numeric() {
        return "number";
    }
    match t.kind() {
        TyKind::Undefined => "undefined",
        TyKind::Bool => "boolean",
        TyKind::Str => "string",
        TyKind::Func(..) => "function",
        TyKind::Object(fields) if fields.iter().any(|f| f.0 == ast::CALL_MEMBER) => "function",
        _ => "object",
    }
}

/// The object (or callee) of a link of an optional chain's spine (a member
/// access, call or `!`), and whether the link is a `?.`.
fn chain_link(e: &ast::Expr) -> Option<(&ast::Expr, bool)> {
    match &e.kind {
        ast::ExprKind::Member {
            object, optional, ..
        }
        | ast::ExprKind::Index {
            object, optional, ..
        } => Some((object, *optional)),
        ast::ExprKind::Call {
            callee, optional, ..
        } => Some((callee, *optional)),
        ast::ExprKind::NonNull(x) => Some((x, false)),
        _ => None,
    }
}

/// [`chain_link`], mutably (no flag for `!`).
fn chain_link_mut(e: &mut ast::Expr) -> Option<(&mut ast::Expr, Option<&mut bool>)> {
    match &mut e.kind {
        ast::ExprKind::Member {
            object, optional, ..
        }
        | ast::ExprKind::Index {
            object, optional, ..
        } => Some((object, Some(optional))),
        ast::ExprKind::Call {
            callee, optional, ..
        } => Some((callee, Some(optional))),
        ast::ExprKind::NonNull(x) => Some((x, None)),
        _ => None,
    }
}

/// How many links below `e` the innermost `?.` link of its spine is.
fn innermost_optional(e: &ast::Expr) -> Option<usize> {
    let (child, optional) = chain_link(e)?;
    match innermost_optional(child) {
        Some(d) => Some(d + 1),
        None => optional.then_some(0),
    }
}

/// The variable a plain assignment `(x = e)` assigns, or the expression.
fn assigned_var(e: &ast::Expr) -> &ast::Expr {
    match &e.kind {
        ast::ExprKind::Assign {
            op: None, target, ..
        } if matches!(target.kind, ast::ExprKind::Ident(_)) => target,
        _ => e,
    }
}
