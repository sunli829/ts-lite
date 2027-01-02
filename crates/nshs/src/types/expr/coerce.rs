//! Implicit conversions: a value used where another type is expected.

use super::is_internal_numeric;
use crate::{
    diagnostics::{codes, map::HashSet, names::MemberName, Diagnostic, Span},
    hir,
    hir::{Const, ExprKind, Members, Ty, TyKind},
    syntax::ast,
    types::{
        hir_build::{error_expr, mk, possible, seq},
        Checker, FnCtx,
    },
};

/// Whether `to` is `from` with literal types in place of their bases (also
/// as array elements): an `as` that only narrows literals.
pub(super) fn literal_narrowing(from: Ty, to: Ty) -> bool {
    if from == to {
        return false;
    }
    if to.within(from) {
        return true;
    }
    match (from.elem(), to.elem()) {
        (Some(a), Some(b))
            if (from == Ty::array(a) && (to == Ty::array(b) || to == Ty::readonly_array(b)))
                || (from == Ty::readonly_array(a) && to == Ty::readonly_array(b)) =>
        {
            a == b || literal_narrowing(a, b)
        }
        _ => false,
    }
}

/// The strings the values of literal type `t` convert to (integers,
/// strings and booleans).
pub(super) fn literal_texts(t: Ty) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for m in t.members() {
        let (_, values) = m.literals()?;
        for v in values {
            out.push(match v {
                hir::Lit::Str(s) => s,
                hir::Lit::Bool(b) => b.to_string(),
                hir::Lit::Num(bits) => {
                    let x = f64::from_bits(bits);
                    if x.fract() != 0.0 || x.abs() >= 1e15 {
                        return None;
                    }
                    format!("{}", x as i64)
                }
            });
        }
    }
    Some(out)
}

/// The value of `e`, seen as a `target` of the same representation. (A
/// checked cast is of the type it checks: it stays one of its own.)
fn seen_as(e: hir::Expr, target: Ty) -> hir::Expr {
    if matches!(e.kind, ExprKind::CheckedCast(_)) {
        let span = e.span;
        return seq(Vec::new(), e, target, span);
    }
    hir::Expr { ty: target, ..e }
}

/// Whether `t` is a `readonly T[]` and nothing more. What is converted to one
/// with properties or fixed elements must have them (see `array_has`).
pub(super) fn reads_only(t: Ty) -> bool {
    t.is_readonly_array() && t.array_ext().is_none()
}

/// Whether `t` is or contains (as a union member or array element) an
/// interface or object type.
fn has_structural(t: Ty) -> bool {
    // (A union may have arrays of itself: `type El = string | El[]`.)
    fn search(t: Ty, seen: &mut Vec<Ty>) -> bool {
        if seen.contains(&t) {
            return false;
        }
        seen.push(t);
        t.is_structural()
            || t.elem().is_some_and(|e| search(e, seen))
            || (t.is_union() && t.members().into_iter().any(|m| search(m, seen)))
    }
    search(t, &mut Vec::new())
}

/// Whether `converted` is `original` with only its static type changed (no
/// conversion node; empty `Seq` wrappers only keep a type).
pub(crate) fn same_value(original: &hir::Expr, converted: &hir::Expr) -> bool {
    fn strip(e: &hir::Expr) -> &hir::Expr {
        match &e.kind {
            ExprKind::Seq { stmts, value } if stmts.is_empty() => strip(value),
            // (A property read by its type or by its name: the same one.)
            ExprKind::IfOpen { closed, .. } => strip(closed),
            _ => e,
        }
    }
    let (a, b) = (strip(original), strip(converted));
    std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind) && a.span == b.span
}

impl Checker<'_> {
    /// Checks `e` and converts it to `target`, reporting a mismatch.
    pub(crate) fn check_expr_coerce(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        target: Ty,
    ) -> hir::Expr {
        // (`{ ... } as any` for a class type: as said to be of that.)
        if matches!(e.kind, ast::ExprKind::As { .. }) && !target.is_dynamic() {
            if let Some(literal) = self.literal_in_cast(ctx, e) {
                if let Some(object) = self.literal_cast(ctx, literal, target) {
                    return object;
                }
            }
        }
        let x = self.check_expr_for(ctx, e, target);
        self.note_any_use(e.span, x.ty, target);
        self.note_evolving_use(ctx, &x, target);
        let x = self.assumed_for(ctx, x, target);
        let x = match self.convert_fresh_array(ctx, e, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        let x = match self.normalized_to_member(ctx, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        let x = match self.methods_as_fields(ctx, x, target) {
            Ok(converted) => return converted,
            Err(x) => x,
        };
        // An object literal constant that does not fit `target` is created
        // in `target`'s layout instead (`note_literal_layout`), before its
        // missing properties are read by name (`implicit_open`).
        if self.note_layouts == crate::types::NoteLayouts::ByName
            && matches!(e.kind, ast::ExprKind::Ident(_))
        {
            let opened = self.opened_ifaces.len();
            let (_, diags) = self.speculate(|c| {
                c.no_implicit_open = true;
                let r = c.coerce(x.clone(), target);
                c.no_implicit_open = false;
                r
            });
            let kept: Vec<Ty> = self
                .opened_ifaces
                .drain(opened..)
                .filter(|t| self.sticky_opened.contains(t))
                .collect();
            self.opened_ifaces.extend(kept);
            if diags
                .iter()
                .any(|d| d.severity == crate::diagnostics::Severity::Error)
            {
                let layouts = self.found_layouts.len();
                self.note_literal_layout(ctx, e, target);
                if self.found_layouts.len() > layouts {
                    self.no_implicit_open = true;
                    let y = self.coerce(x, target);
                    self.no_implicit_open = false;
                    return y;
                }
            }
        }
        let mark = self.diags.len();
        let y = self.converted_in_place(ctx, x, target, |c, x| c.coerce(x, target));
        if self.has_errors_since(mark) {
            self.note_literal_layout(ctx, e, target);
        }
        y
    }

    /// A value with methods (a class instance, an interface value, a
    /// `Signal<boolean>`) where an object type of function properties is
    /// expected (`{ set: (v: boolean) => void }`): a new object of its
    /// methods, bound (`{ set: x.set }`).
    fn methods_as_fields(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let want = target.non_null();
        let TyKind::Object(fields, _) = want.kind() else {
            return Err(x);
        };
        if fields.is_empty()
            || x.ty.is_nullable()
            || x.ty.is_union()
            || x.ty.is_dynamic()
            || matches!(x.ty.kind(), TyKind::Object(..))
            || fields
                .iter()
                .any(|(_, t)| t.non_null().signature().is_none())
        {
            return Err(x);
        }
        if self.can_coerce_to(x.ty, target) {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x.clone(), &mut stmts);
        let props: Vec<(ast::Ident, ast::Expr)> = fields
            .iter()
            .map(|(n, _)| {
                let id = ast::Ident {
                    name: n.clone(),
                    span,
                };
                let read = ast::Expr {
                    kind: ast::ExprKind::Member {
                        object: Box::new(tmp.clone()),
                        property: id.clone(),
                        optional: false,
                    },
                    span,
                };
                (id, read)
            })
            .collect();
        let object = ast::Expr {
            kind: ast::ExprKind::Object(props),
            span,
        };
        let (value, d) = self.speculate(|c| c.check_expr_coerce(ctx, &object, want));
        if d.has_errors() {
            return Err(x);
        }
        let ty = value.ty;
        let value = seq(stmts, value, ty, span);
        Ok(self.coerce(value, target))
    }

    /// `x`, an expression of its own, converted to `target`.
    pub(crate) fn coerce_value(&mut self, ctx: &mut FnCtx, x: hir::Expr, target: Ty) -> hir::Expr {
        self.note_evolving_use(ctx, &x, target);
        let x = self.assumed_for(ctx, x, target);
        self.converted_in_place(ctx, x, target, |c, x| c.coerce(x, target))
    }

    /// A value of a normalized object type (`{ x: number | undefined; y:
    /// number | undefined }`, from `c ? { x: 1 } : { y: 2 }`) used as a
    /// union of object types it does not convert to (`{ x: number } | {
    /// y: number }`): the first member whose required properties the value
    /// has (not `undefined`) at run time, created from it, as TypeScript's
    /// union of the literals' types converts member by member.
    fn normalized_to_member(
        &mut self,
        ctx: &mut FnCtx,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        let crate::hir::TyKind::Object(have, _) = x.ty.kind() else {
            return Err(x);
        };
        if !target.is_union()
            || crate::types::typeops::tuple_elems(x.ty).is_some()
            || !have.iter().any(|(_, t)| t.has_member(Ty::Undefined))
            || self.can_coerce_to(x.ty, target)
        {
            return Err(x);
        }
        // (Members with the value's properties only, each required one of
        // them maybe present in the value.)
        let mut plans: Vec<(Ty, Vec<(String, bool)>)> = Vec::new();
        for m in target.members() {
            if !m.is_structural() || m.elem().is_some() || m.dict_value().is_some() {
                continue;
            }
            let Some(want) = self.fields_of(m) else {
                continue;
            };
            let Some(ms) = self.members_of(m) else {
                continue;
            };
            if ms.methods.iter().any(|m| !m.0.is_accessor()) || want.is_empty() {
                continue;
            }
            let mut props = Vec::new();
            let fits = want.iter().all(|(n, t)| {
                let required = !t.has_member(Ty::Undefined);
                match have.iter().find(|h| h.0 == *n) {
                    Some((_, h)) => {
                        let inner = if required { h.non_null() } else { *h };
                        props.push((n.clone(), required));
                        self.can_coerce_to(inner, *t)
                    }
                    None => !required,
                }
            });
            if fits && props.iter().any(|p| p.1) {
                plans.push((m, props));
            }
        }
        if plans.is_empty() {
            return Err(x);
        }
        let span = x.span;
        let ex = |kind| ast::Expr { kind, span };
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let read = |n: &str| {
            ex(ast::ExprKind::Member {
                object: Box::new(tmp.clone()),
                property: ast::Ident {
                    name: n.to_string(),
                    span,
                },
                optional: false,
            })
        };
        let undef = || {
            ex(ast::ExprKind::Ident(ast::Ident {
                name: "undefined".into(),
                span,
            }))
        };
        // The members' objects, the last one taken when no other is.
        let mut chain: Option<hir::Expr> = None;
        for (i, (m, props)) in plans.iter().enumerate().rev() {
            let object = ex(ast::ExprKind::Object(
                props
                    .iter()
                    .map(|(n, required)| {
                        let v = if *required {
                            ex(ast::ExprKind::NonNull(Box::new(read(n))))
                        } else {
                            read(n)
                        };
                        (
                            ast::Ident {
                                name: n.clone(),
                                span,
                            },
                            v,
                        )
                    })
                    .collect(),
            ));
            let built = self.check_expr_coerce(ctx, &object, *m);
            let built = self.coerce(built, target);
            chain = Some(match chain {
                None if i == plans.len() - 1 => built,
                None => built,
                Some(rest) => {
                    let test = props
                        .iter()
                        .filter(|p| p.1)
                        .map(|(n, _)| {
                            ex(ast::ExprKind::Binary {
                                op: ast::BinaryOp::Ne,
                                lhs: Box::new(read(n)),
                                rhs: Box::new(undef()),
                            })
                        })
                        .reduce(|a, b| {
                            ex(ast::ExprKind::Logical {
                                op: ast::LogicalOp::And,
                                lhs: Box::new(a),
                                rhs: Box::new(b),
                            })
                        })
                        .expect("a required property");
                    let cond = self.check_cond(ctx, &test);
                    mk(
                        ExprKind::Cond {
                            cond: Box::new(cond),
                            then: Box::new(built),
                            else_: Box::new(rest),
                        },
                        target,
                        span,
                    )
                }
            });
        }
        Ok(seq(stmts, chain.expect("a member"), target, span))
    }

    /// A new array (not a variable's or a property's: a call's result, a
    /// literal) whose elements convert to those of the array type `target`
    /// but are represented differently (object literals for `Touchdown[]`):
    /// a new array of the converted elements, as nothing else refers to
    /// the first one.
    fn convert_fresh_array(
        &mut self,
        ctx: &mut FnCtx,
        e: &ast::Expr,
        x: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        use ast::ExprKind as E;
        if matches!(
            e.kind,
            E::Ident(_) | E::Member { .. } | E::Index { .. } | E::This | E::Chain(_)
        ) {
            return Err(x);
        }
        let Some(from) = x.ty.elem().filter(|_| !x.ty.is_union()) else {
            return Err(x);
        };
        let arrays: Vec<Ty> = target
            .members()
            .into_iter()
            .filter(|m| m.elem().is_some())
            .collect();
        let [want] = arrays[..] else {
            return Err(x);
        };
        let to = want.elem().expect("an array");
        if from == to
            || x.ty.within(want)
            || !from.is_structural()
            || to.is_union()
            || !self.can_coerce_to(from, to)
        {
            return Err(x);
        }
        let span = x.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, x, &mut stmts);
        let ex = |kind| ast::Expr { kind, span };
        let item = ast::Ident {
            name: "#item".into(),
            span,
        };
        let map = ex(E::Call {
            optional: false,
            callee: Box::new(ex(E::Member {
                object: Box::new(tmp),
                property: ast::Ident {
                    name: "map".into(),
                    span,
                },
                optional: false,
            })),
            type_args: Vec::new(),
            args: vec![ex(E::Lambda(Box::new(ast::Lambda {
                name: None,
                inferred_name: None,
                params: vec![ast::Param {
                    name: item.clone(),
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: None,
                body: ast::LambdaBody::Expr(Box::new(ex(E::Ident(item)))),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            })))],
        });
        let value = self.check_expr(ctx, &map, Some(want));
        let value = self.coerce(value, target);
        let ty = value.ty;
        Ok(seq(stmts, value, ty, span))
    }

    /// Applies an implicit conversion to `target`, or reports a mismatch.
    pub(crate) fn coerce(&mut self, e: hir::Expr, target: Ty) -> hir::Expr {
        if e.ty == target || e.ty == Ty::Error || target == Ty::Error {
            return e;
        }
        // (Where values of other types are taken too, the one that is there:
        // `new Date(row.at)`, whose type may only be said to be `Date`.)
        let several = || target.is_union() && target.non_null().is_union();
        if target.is_dynamic() || several() && !has_structural(target) {
            return self.as_it_is(e, &mut |c, e| c.convert(e, target));
        }
        self.convert(e, target)
    }

    /// [`Self::coerce`] for a value whose type says what it is.
    fn convert(&mut self, e: hir::Expr, target: Ty) -> hir::Expr {
        if e.ty == target {
            return e;
        }
        let e = match self.converts_any {
            true => match self.converted_values(e, target) {
                Ok(converted) => return converted,
                Err(e) => e,
            },
            false => e,
        };
        // `any` as `void` / `undefined` (assignable to everything, as in
        // TypeScript): the value dropped (`resolve(v)` of a
        // `Promise<void>`).
        if e.ty == Ty::Any && (target == Ty::Void || target == Ty::Undefined) {
            return self.narrow_checked(e, Ty::Void);
        }
        if target.dict_value().is_some() && self.is_numeric_enum(e.ty) {
            let e = self.coerce(e, Ty::Any);
            return self.cast_dynamic(e, target);
        }
        // (A union with a recursive alias among its members: as the union
        // of their members, the value then of the type as written.)
        let flat = target.flat();
        if flat != target {
            let mut y = self.coerce(e, flat);
            if y.ty == flat {
                y.ty = target;
            }
            return y;
        }
        if let Some(class) = self.class_index(e.ty.non_null()) {
            if self.classes[class].template.is_some() && self.probing == 0 {
                let ifaces = target.members().into_iter().filter(|m| m.is_structural());
                self.views.as_ifaces.extend(ifaces.map(|m| (class, m)));
            }
        }
        // (An argument of `Object.values`, see `optional`.)
        if let hir::TyKind::Object(fields, hir::ObjectKind::Optional(_)) = target.kind() {
            if matches!(e.ty.kind(), hir::TyKind::Object(own, _) if own == fields) {
                return seen_as(e, target);
            }
        }
        // An array with properties: converted as the array it is, then seen
        // as of its type (see `array_has`).
        let ext = |t: &Ty| t.array_ext().is_some();
        let from = e.ty;
        if (from.has_ext() || target.has_ext())
            && (from.array_ext().is_some() || target.members().iter().any(ext))
            && !target.members().contains(&from)
        {
            let to = target.members().into_iter().find(|t| {
                (t.array_ext()).is_some_and(|(base, want)| self.array_has(from, base, want))
            });
            if let Some((t, (base, _))) = to.and_then(|t| Some((t, t.array_ext()?))) {
                let own = e.ty.without_ext();
                let array = self.coerce(seen_as(e, own), base);
                if array.ty != base {
                    return array;
                }
                return self.coerce(seen_as(array, t), target);
            }
            if from.array_ext().is_some() {
                return self.coerce(seen_as(e, from.without_ext()), target);
            }
        }
        if let Some(view) = self.read_only_view(e.ty, target, e.span) {
            let e = self.convert(e, view);
            return self.convert(e, target);
        }
        // (Strings all, as TypeScript has it. Also one that may be a
        // `string[]`, `s.match(re) ?? []`, which is stored alike.)
        let matched = e.ty.is_match()
            || e.ty.is_union()
                && e.ty.members().iter().any(|m| m.is_match())
                && (e.ty.members().iter()).all(|m| m.is_match() || *m == Ty::array(Ty::Str));
        if matched
            && matches!(target.non_null().kind(), TyKind::Array(t) | TyKind::ReadonlyArray(t) if *t == Ty::Str)
        {
            let span = e.span;
            let mut groups = self.call_prelude_fn_hir(
                crate::types::prelude::PreludeFn::AllMatched,
                &[],
                vec![e],
                span,
            );
            groups.ty = target.non_null();
            return self.convert(groups, target);
        }
        // A promise of another type argument, one of them `unknown` or `any`
        // (`Promise<any>` as `Promise<string[]>` and back, as in
        // TypeScript), or an `unknown` / `any` value as a promise (one of
        // any type argument): a promise settled as it is, its value checked.
        if let Some(to) = self.promise_elem(target) {
            let retype = match self.promise_elem(e.ty) {
                Some(from) => from != to && (from.is_dynamic() || to.is_dynamic()),
                None => e.ty.is_dynamic(),
            };
            if retype {
                let mut e = e;
                // (`unknown` and `any` values are the same: it is the
                // promise. One of `never` has no value at all.)
                let from = self.promise_elem(e.ty);
                if from == Some(Ty::Never) || from.is_some_and(Ty::is_dynamic) && to.is_dynamic() {
                    match self.cast_view(e, target) {
                        Ok(x) => return x,
                        Err(x) => e = x,
                    }
                }
                let span = e.span;
                let promise = crate::types::prelude::PreludeClass::Promise;
                let x = self.call_prelude_static_hir(promise, "retype", &[to], vec![e], span);
                return self.coerce(x, target);
            }
        }
        // (A value of such a union whose members are the target's, `Nodes
        // | undefined` for `Nodes`, `Nodes` itself holding `undefined`.)
        if e.ty.is_union() {
            let sf = e.ty.flat();
            let (a, b) = (sf.members(), target.members());
            if sf != e.ty && a.iter().all(|m| b.contains(m)) && b.iter().all(|m| a.contains(m)) {
                return seen_as(e, target);
            }
        }
        // A value of an interface extending a class (`interface Buffer
        // extends Uint8Array`) as that class or one of its bases: checked to
        // be an instance (TypeScript, structural, does not check).
        if let Some(base) = self
            .iface_index(e.ty)
            .and_then(|i| self.ifaces[i].class_base)
        {
            let class_ty = target.members().into_iter().find(|m| {
                self.class_index(*m)
                    .is_some_and(|c| self.is_subclass(base, c))
            });
            if let Some(ct) = class_ty {
                self.register_cast_target(ct);
                let span = e.span;
                let x = mk(ExprKind::CheckedCast(Box::new(e)), ct, span);
                return self.coerce(x, target);
            }
        }
        // (Objects of any kind may be put into it there.)
        if let Some(elem) = e.ty.elem() {
            let written = self.probing == 0 && !self.in_prelude(e.span);
            if target == Ty::array(Ty::Any) && !elem.is_dynamic() && written {
                self.open_dynamic_target(elem, &mut HashSet::default());
            }
        }
        // (Arrays of such unions, `readonly (MenuItem | null)[]` for the
        // array of `MenuItem`'s members and `null`: the same type.)
        if let (Some(a), Some(b)) = (e.ty.elem(), target.elem()) {
            let (fa, fb) = (a.flat(), b.flat());
            let (ma, mb) = (fa.members(), fb.members());
            if a != b
                && (fa != a || fb != b)
                && e.ty.is_readonly_array() == target.is_readonly_array()
                && target.array_ext().is_none()
                && e.ty.tuple_array().is_none()
                && ma.iter().all(|m| mb.contains(m))
                && mb.iter().all(|m| ma.contains(m))
            {
                return seen_as(e, target);
            }
        }
        // A literal type is its base (the same representation).
        if e.ty.lit_within(target) {
            return seen_as(e, target);
        }
        let mut e = e;
        if e.ty.is_literal() && !target.is_literal() && !target.is_union() {
            e.ty = e.ty.repr();
            if e.ty == target {
                return e;
            }
        }
        // A `number` of user code where the prelude or an extension takes an
        // integer (`xs.slice(n)`, `bytes[i] = v`): converted as JavaScript
        // does (user code has only `number`, design doc 1.3).
        if is_internal_numeric(target) && e.ty == Ty::F64 && !self.in_prelude(e.span) {
            let span = e.span;
            return mk(ExprKind::Convert(Box::new(e)), target, span);
        }
        // A function whose result is a subtype of the expected one with the
        // same representation (`() => Promise<void>` as `() => void |
        // Promise<void>`), or any function where one returning `void` is
        // expected (its result is not used, as in TypeScript), and whose
        // parameters are supertypes of the expected ones with the same
        // representation (parameters are contravariant, as in TypeScript:
        // `(e: { offset: { y: number } }) => void` as `(e: ScrollEvent) =>
        // void`): the same function. (Also as such a member of a union:
        // `(() => void) | undefined`.)
        // (A function that may be `undefined` likewise.)
        // (One that is a member itself, `[read, set]`'s `() => any` beside a
        // `(v: any) => boolean`, stays as it is.)
        let fty = e.ty.non_null();
        let own_member = target.is_union() && target.members().contains(&fty);
        if fty.signature().is_some() && !own_member {
            self.open_passed_dynamically(fty, target);
            let members = if target.signature().is_some() {
                Members::One([target])
            } else if target.is_union() {
                target.members()
            } else {
                Members::default()
            };
            for m in members {
                let mut opened = Vec::new();
                if !self.fn_retypes(fty, m, &mut opened) {
                    continue;
                }
                let m = if fty == e.ty {
                    m
                } else {
                    let t = Ty::union([m, e.ty.nullish_part()]);
                    if !self.same_repr_subtype(t, target) {
                        continue;
                    }
                    t
                };
                if !opened.is_empty() {
                    self.perf(
                        codes::PERF_OPEN_IFACE,
                        format!(
                            "`{}` used as `{}`: the properties of its parameters are read by name at run time",
                            e.ty, m
                        ),
                        e.span,
                        "give the parameters the types the function is called with",
                    );
                }
                e.ty = m;
                return if m == target {
                    e
                } else {
                    self.coerce(e, target)
                };
            }
        }
        // An instance of a generic class as another whose type arguments it
        // converts to (see `views`).
        self.view_as(e.ty, target, e.span);
        // An optional callback as one of another function type
        // (`(() => void) | undefined` as `((e: PressEvent) => void) |
        // undefined`): through a function adapting the function member.
        if let Some(f) = self.optional_callback_adapter(e.ty, target) {
            let span = e.span;
            return mk(
                ExprKind::Call {
                    func: f,
                    args: vec![e],
                },
                target,
                span,
            );
        }
        // A function of another signature (`(i: number) => string` as
        // `(value: number, index: number) => string | null`, as in
        // TypeScript): a function calling it.
        let mut members = if target.signature().is_some() {
            vec![target]
        } else {
            target.members().to_vec()
        };
        // (`(...args) => T` takes what a caller of any of them passes: the
        // member called with the most arguments.)
        if e.ty.has_rest() {
            let passes = |t: &Ty| t.signature().map_or(0, |(params, _)| params.len());
            members.sort_by_key(|m| std::cmp::Reverse((m.has_rest(), passes(m))));
        }
        if e.ty.signature().is_some() && !members.contains(&e.ty) {
            let f = e.clone();
            for m in members {
                let w = self
                    .fn_adapter(&f, m)
                    .or_else(|| self.callable_object(&f, m));
                if let Some(w) = w {
                    return if m == target {
                        w
                    } else {
                        self.coerce(w, target)
                    };
                }
            }
        }
        // One of several functions as a function each of them may be used as:
        // called as what it is.
        if self.functions_as(e.ty, target) {
            let any = self.coerce(e, Ty::Any);
            return self.cast_dynamic(any, target);
        }
        // An array, or a tuple stored as an array (see `Ty::tuple_array`),
        // as an array of supertypes of its elements (also a member of a
        // union): the same array (a change through either is seen through
        // the other, as in JavaScript); see `array_view`.
        // (`E[] | null` as `T[] | null`: the array as such, `null` as it is.)
        let nullish = (e.ty.is_nullable()
            && e.ty.non_null() != Ty::Never
            && !e.ty.non_null().is_union()
            && e.ty
                .nullish_part()
                .members()
                .iter()
                .all(|m| target.members().contains(m)))
        .then(|| e.ty.nullish_part());
        // (A union with an array of such literals, `on ? steps(1) : "none"`,
        // see `literals_fit`: that member alike.)
        if nullish.is_none() && e.ty.is_union() && !self.merged_literals.is_empty() {
            let of_literals =
                |c: &Self, m: Ty| m.elem().is_some_and(|x| c.merged_literals.contains_key(&x));
            let members = e.ty.members();
            if let Some(m) = members.iter().copied().find(|&m| of_literals(self, m)) {
                let view = self.array_view(m, target).filter(|v| v.0 != m);
                if let Some((arr, opened)) = view {
                    self.note_array_upcast(m, arr);
                    self.open_ifaces_of(&opened);
                    let rest = members.iter().copied().filter(|&x| x != m);
                    let ty = Ty::union(rest.chain([arr]));
                    return self.coerce(seen_as(e, ty), target);
                }
            }
        }
        let view_from = if nullish.is_some() {
            e.ty.non_null()
        } else {
            e.ty
        };
        if let Some((arr, opened)) = self.array_view(view_from, target) {
            let span = e.span;
            // (The array type of the values, for the itables of `arr`'s
            // interfaces.)
            let own = match view_from.tuple_fields() {
                Some(es) if es.iter().all(|&x| x == es[0]) => Ty::array(es[0]),
                Some(_) => view_from.tuple_array().expect("tuple stored as an array"),
                None => view_from,
            };
            self.note_array_upcast(own, arr);
            if !opened.is_empty() {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "the elements of `{}` used as `{}`: their properties are read by name at run time",
                        e.ty,
                        arr.elem().expect("array type")
                    ),
                    span,
                    "build the elements with all of their properties",
                );
                self.open_ifaces_of(&opened);
            }
            let ty = nullish.map_or(arr, |n| Ty::union([arr, n]));
            let e = seq(Vec::new(), e, ty, span);
            return self.coerce(e, target);
        }
        // A value of an object type as a dictionary (`{ a: string }` for
        // `Record<string, string> | null`; TypeScript's implicit index
        // signature of object types): the same object, or a copy when its
        // properties have to be converted.
        if self.is_non_primitive(e.ty) {
            if let Some(d) = self.dict_for(e.ty, target).filter(|&d| d != e.ty) {
                if self.dict_view(e.ty, d) {
                    let span = e.span;
                    let object = self.coerce(e, Ty::Any);
                    return self.coerce(seq(Vec::new(), object, d, span), target);
                }
                if let Some(x) = self.dict_copy(&e, d) {
                    return self.coerce(x, target);
                }
            }
        }
        // One of several object types, each of which is used as a dictionary
        // as it is: likewise the same object.
        if let Some(d) = Self::dict_member(target).filter(|_| e.ty.is_union()) {
            let fits = e.ty.members().into_iter().all(|m| match m.is_nullish() {
                true => target.has_member(m),
                false => m == d || self.is_non_primitive(m) && self.dict_view(m, d),
            });
            let ty = Ty::union([d, e.ty.nullish_part()]);
            if fits && ty != e.ty {
                let span = e.span;
                let object = self.coerce(e, Ty::Any);
                return self.coerce(seq(Vec::new(), object, ty, span), target);
            }
        }
        // A number or a boolean (or one of a union's) as `{}`, which every
        // value but `null` and `undefined` is.
        let from = e.ty.members();
        let prims = from.iter().any(|m| m.is_numeric() || m.repr() == Ty::Bool);
        if prims && (from.iter()).all(|&m| !m.is_nullish() || target.has_member(m)) {
            let empty = (target.members().into_iter()).find(|&m| self.is_empty_object(m));
            if let Some(empty) = empty {
                let span = e.span;
                let boxed = self.coerce(e, Ty::Any);
                let value = Ty::union([empty, target]);
                return match value == target {
                    true => seq(Vec::new(), boxed, target, span),
                    false => self.coerce(seq(Vec::new(), boxed, empty, span), target),
                };
            }
        }
        // A function with properties as a function: its function. (Of a
        // generic one, its instance for the function type; as `any`, that for
        // values of any types.)
        let as_function = target.non_null().signature().is_some()
            || target.is_dynamic() && self.generic_function(e.ty).is_some();
        if as_function && e.ty.signature().is_none() {
            if let Some(f) = self.function_of(e.clone(), Some(target)) {
                return self.coerce(f, target);
            }
        }
        // A value of type `never` (in unreachable code, e.g. a parameter of
        // a generic function narrowed by `typeof` to no member) where a
        // value of a concrete type is expected: evaluated, then a
        // placeholder of that type.
        // (Of a union, a placeholder of its first member: the result of a
        // call of ambient overloads, whose implementation returns `never`.)
        if let (ExprKind::Impossible(_), true) = (&e.kind, target != Ty::Never) {
            if target.is_dynamic() || self.castable(target) {
                let span = e.span;
                let value = self.coerce(possible(e), Ty::Any);
                return match target.is_dynamic() {
                    true => self.coerce(value, target),
                    false => {
                        let value = self.narrow_checked(value, target);
                        hir::Expr { span, ..value }
                    }
                };
            }
        }
        if e.ty == Ty::Never {
            if target.is_dynamic() || target == Ty::Void || target == Ty::Never {
                return e;
            }
            let span = e.span;
            let value = if target.is_union() {
                let first = target.members()[0];
                self.coerce(crate::types::stmt::zero_value(first, span), target)
            } else {
                crate::types::stmt::zero_value(target, span)
            };
            return seq(vec![hir::Stmt::Expr(e)], value, target, span);
        }
        // A `void` result where `undefined` is expected (e.g.
        // `Promise<void>` holds `undefined`, so `T | Promise<T>` of it is
        // `undefined | Promise<undefined>`): evaluated, then `undefined`.
        if e.ty == Ty::Void && target.has_member(Ty::Undefined) {
            let span = e.span;
            let undef = seq(
                vec![hir::Stmt::Expr(e)],
                mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span),
                Ty::Undefined,
                span,
            );
            return if target == Ty::Undefined {
                undef
            } else {
                self.coerce(undef, target)
            };
        }
        // (`any` too, checked to be one at run time.)
        let to_any_of = matches!(target, Ty::AnyObject | Ty::AnyFunction);
        if to_any_of && e.ty == Ty::Any {
            let span = e.span;
            return mk(ExprKind::CheckedCast(Box::new(e)), target, span);
        }
        if to_any_of && !self.is_any_of(e.ty, target) {
            // `object` takes objects, arrays and functions only.
            if e.ty != Ty::Error {
                let help = if target == Ty::AnyFunction {
                    "only functions and classes are of type `Function`"
                } else if e.ty.is_dynamic() {
                    "narrow the value first, e.g. with `instanceof` or `Array.isArray`"
                } else {
                    "primitives, `null` and `undefined` are not objects"
                };
                self.diags
                    .push(self.not_of(e.ty, target).with_span(e.span).with_help(help));
            }
            return error_expr(e.span);
        }
        if target.is_dynamic() {
            // A function called through `any` gets `any` arguments, which
            // convert to its parameters' types: their objects may be
            // dynamic ones (`JSON.parse`'s), read by name.
            match e.kind {
                ExprKind::Closure { func, .. } => self.open_called_closure(func, e.ty),
                _ => self.open_called_dynamically(e.ty),
            }
            // Any value becomes `any` / `unknown`; primitives are boxed.
            if e.ty.is_dynamic() || e.ty.is_reference() {
                // Same representation; wrapped so that the expression keeps
                // its own type (array literals need their element type).
                let span = e.span;
                return seq(Vec::new(), e, target, span);
            }
            let span = e.span;
            if e.ty == Ty::Void {
                // (`undefined` once it ran, as TypeScript lets `void` be
                // `unknown`: `onSelect: () => sig.set(v)` for `() => unknown`.)
                let undef = seq(
                    vec![hir::Stmt::Expr(e)],
                    mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span),
                    Ty::Undefined,
                    span,
                );
                return self.coerce(undef, target);
            }
            return mk(ExprKind::BoxValue(Box::new(e)), target, span);
        }
        if e.ty.is_dynamic() {
            return self.cast_dynamic(e, target);
        }
        if self.any_elements_as(e.ty, target) {
            let any = self.coerce(e, Ty::Any);
            return self.cast_dynamic(any, target);
        }
        if target.is_union() || target.is_nullish() {
            // A union whose members are members of `target` or references
            // to subtypes of its reference members (`VS | IS | undefined`
            // for `VS | undefined`, `IS` extending `VS`): as it is, the
            // representation being the same.
            return match self.coerce_to_union(e, target) {
                Ok(e) => e,
                Err(e) => {
                    // An object as the object type of `S | undefined`.
                    let rest: Vec<Ty> = target
                        .members()
                        .into_iter()
                        .filter(|m| !m.is_nullish())
                        .collect();
                    // (Or of an object type among the members.)
                    // A nullable value whose `null` / `undefined` the target
                    // has: its other part so (references either way).
                    let mut e = e;
                    let nullish = e.ty.nullish_part();
                    let nullish_ok = !e.ty.is_nullable()
                        || nullish
                            .members()
                            .iter()
                            .all(|m| target.members().contains(m));
                    if nullish_ok && (target.is_nullable() || rest.len() > 1) {
                        let full = e.ty;
                        e.ty = full.non_null();
                        // (A `readonly` array among them for an array: its
                        // elements read as the target's, see `open_fit`.)
                        let array = e.ty.non_null().elem().is_some();
                        let rest: Vec<Ty> = rest
                            .into_iter()
                            .filter(|s| s.is_structural() || (array && reads_only(*s)))
                            .collect();
                        // (One it converts to, its absent optional
                        // properties read by name, see `conversion_mismatch`.)
                        if !e.ty.is_union() {
                            let fits: Vec<Ty> = rest
                                .iter()
                                .copied()
                                .filter(|&s| {
                                    s.is_structural()
                                        && self.conversion_mismatch(e.ty, s) == Some(None)
                                })
                                .collect();
                            if let [s] = fits[..] {
                                let mut x = self.coerce(e, s);
                                if full.is_nullable() {
                                    x.ty = Ty::union([s, nullish]);
                                }
                                return self.coerce(x, target);
                            }
                        }
                        for s in rest {
                            match self.implicit_open(e, s) {
                                Ok(mut e) => {
                                    if full.is_nullable() {
                                        e.ty = Ty::union([s, nullish]);
                                    }
                                    return self.coerce(e, target);
                                }
                                Err(back) => e = back,
                            }
                        }
                        e.ty = full;
                    }
                    // A function as the one function type among the
                    // members (`() => object` for `IS | (() => IS) |
                    // undefined`), converted to it; a function with
                    // properties (`Signal<T>`) by its function (`#call`).
                    let callable = if e.ty.signature().is_some() {
                        Some(e.clone())
                    } else if self.generic_function(e.ty).is_some() {
                        let mut fns = target.members().into_iter();
                        let f = fns.find(|m| m.signature().is_some());
                        self.function_of(e.clone(), f)
                    } else if !e.ty.is_union() && e.ty.is_structural() {
                        self.call_member(e.clone())
                            .filter(|f| f.ty.signature().is_some())
                    } else {
                        None
                    };
                    if let Some(fe) = callable {
                        let fns: Vec<Ty> = target
                            .members()
                            .into_iter()
                            .filter(|m| m.signature().is_some())
                            .collect();
                        if let [f] = fns[..] {
                            if self.can_coerce_to(fe.ty, f) {
                                let x = self.coerce(fe, f);
                                return self.coerce(x, target);
                            }
                        }
                    }
                    // (A union with such an object among its members.)
                    if e.ty.is_union() {
                        match self.implicit_open(e, target) {
                            Ok(e) => return e,
                            Err(back) => e = back,
                        }
                    }
                    self.diags.push(self.not_of(e.ty, target).with_span(e.span));
                    error_expr(e.span)
                }
            };
        }
        if e.ty.is_union()
            && e.ty.members().iter().all(|m| {
                m.is_reference()
                    && !m.is_nullish()
                    && (*m == target
                        || self.upcasts_to(*m, target)
                        || (target.is_structural()
                            && self.conversion_mismatch(*m, target) == Some(None)))
            })
        {
            // References to subclasses of `target`, or values of an
            // interface `target` (in a union, references are not boxed: the
            // representation is the same).
            for m in e.ty.members() {
                if crate::types::proto::is_builtin_impl(m) {
                    self.note_builtin_impl(m, target, e.span);
                }
                self.note_array_upcast(m, target);
            }
            return seen_as(e, target);
        }
        if e.ty.is_union() || e.ty.is_nullish() {
            let e = match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            };
            self.union_mismatch(&e, target);
            return error_expr(e.span);
        }
        if e.ty.widens_to(target) {
            let span = e.span;
            return mk(ExprKind::Convert(Box::new(e)), target, span);
        }
        if self.upcasts_to(e.ty, target) {
            // A subclass reference is a valid base class reference.
            self.note_array_upcast(e.ty, target);
            return seen_as(e, target);
        }
        if let Some(mismatch) = self.conversion_mismatch(e.ty, target) {
            match mismatch {
                None => {
                    // Object references are used as they are; member access
                    // goes through itables (built-in values get theirs when
                    // converted).
                    if crate::types::proto::is_builtin_impl(e.ty) {
                        self.note_builtin_impl(e.ty, target, e.span);
                        // (Kept as an expression of its own type: array
                        // literals are built from it.)
                        let span = e.span;
                        return mk(ExprKind::Convert(Box::new(e)), target, span);
                    }
                    return seen_as(e, target);
                }
                Some(reason) => {
                    let e = match self.implicit_open(e, target) {
                        Ok(e) => return e,
                        Err(e) => e,
                    };
                    self.diags.push(
                        self.not_of(e.ty, target)
                            .with_span(e.span)
                            .with_note(reason),
                    );
                    return error_expr(e.span);
                }
            }
        }
        // An array of objects lacking optional properties as a `readonly`
        // array of the object type (see `open_fit`).
        let e = if reads_only(target.non_null()) && e.ty.elem().is_some() {
            match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            }
        } else {
            e
        };
        // (A function returning an error's type: that error is reported.)
        if e.ty.signature().is_some_and(|(_, r)| r == Ty::Error) {
            return error_expr(e.span);
        }
        let mut d = self.not_of(e.ty, target).with_span(e.span);
        if self.trial {
            self.diags.push(d);
            return error_expr(e.span);
        }
        if e.ty.is_numeric() && target.is_numeric() && !e.ty.is_literal() && !target.is_literal() {
            let conv = match target {
                Ty::F64 => "f64".to_string(),
                t => t.name(),
            };
            d = d.with_help(format!(
                "`{}` does not convert to `{target}` without loss; convert explicitly with \
                 `{conv}(...)`",
                e.ty
            ));
        }
        if crate::types::typeops::tuple_elems(e.ty).is_some_and(|es| !es.is_empty()) {
            if let Some(te) = target.non_null().elem() {
                d = d.with_help(if e.ty.tuple_array().is_some() {
                    format!(
                        "a tuple used as an array is the same array: its elements must be values of \
                         `{te}` with the same representation; copy it into an array with `[...t]`"
                    )
                } else {
                    "a tuple of elements of different representations is a fixed-length struct, \
                     not an array; copy it into one with `[...t]`"
                        .to_string()
                });
            }
        }
        if let (Some(fe), Some(te)) = (e.ty.elem(), target.elem()) {
            if e.ty.is_readonly_array() && !target.is_readonly_array() {
                d = d.with_help("a `readonly` array cannot be changed; copy it with `[...a]`");
            } else if fe != te && self.same_repr_subtype(fe, te) {
                d = d.with_help(format!(
                    "an array of `{te}` could be given other `{te}` values; take a `readonly {te}[]` if it is only read"
                ));
            }
        }
        self.diags.push(d);
        error_expr(e.span)
    }

    /// The error of a value of type `found` where one of `target` is needed.
    fn not_of(&self, found: Ty, target: Ty) -> Diagnostic {
        let message = match self.trial {
            true => String::new(),
            false => format!("expected `{target}`, found `{found}`"),
        };
        Diagnostic::error(codes::TYPE_MISMATCH, message)
    }

    /// Converts an `unknown` value to a static type (an error: it must be
    /// narrowed).
    pub(crate) fn cast_dynamic(&mut self, e: hir::Expr, target: Ty) -> hir::Expr {
        let e = match self.converts_any && e.ty == Ty::Any {
            true => match self.converted_any(e, target) {
                Ok(x) => return x,
                Err(e) => e,
            },
            false => e,
        };
        // An `any` value converts with a check at run time (design doc
        // 11.17).
        let promised = match e.ty == Ty::Any && target.is_union() {
            true => self.any_to_promise_or(target),
            false => None,
        };
        if promised.is_none()
            && e.ty == Ty::Any
            && (self.castable(target) || target.non_null().is_structural())
        {
            self.perf(
                codes::PERF_DYN_PROP,
                format!("`any` value checked and converted to `{target}` at run time"),
                e.span,
                "give the value a type",
            );
            // (Its objects, of no class with an itable for them, as a JSON
            // object: their properties read by name, checked when read.)
            self.open_dynamic_target(target, &mut HashSet::default());
            return self.narrow_expr(e, target);
        }
        // A function type, or a union with one: through an adapter calling
        // the value at run time.
        if e.ty == Ty::Any {
            if let Some(f) = promised.or_else(|| self.any_to_callable(target)) {
                self.perf(
                    codes::PERF_DYN_PROP,
                    format!("`any` value checked and converted to `{target}` at run time"),
                    e.span,
                    "give the value a type",
                );
                let span = e.span;
                return mk(
                    ExprKind::Call {
                        func: f,
                        args: vec![e],
                    },
                    target,
                    span,
                );
            }
        }
        // An `object` for an object type with optional properties only:
        // read by name (see `open_fit`).
        let e = if e.ty == Ty::AnyObject {
            match self.implicit_open(e, target) {
                Ok(e) => return e,
                Err(e) => e,
            }
        } else {
            e
        };
        if has_structural(target) {
            // A dynamic object has no fixed layout: it cannot become an
            // interface or object type without a copy (design doc 3.9).
            self.diags.push(
                Diagnostic::error(
                    codes::TYPE_MISMATCH,
                    format!("a value of type `{}` cannot be used as `{target}`", e.ty),
                )
                .with_span(e.span)
                .with_help(
                    "for JSON, parse into the type (`JSON.parse<T>(text)`, or `JSON.parse(text)` where `T` is expected); for a class instance, narrow with `instanceof`",
                ),
            );
            return error_expr(e.span);
        }
        self.diags.push(
            Diagnostic::error(
                codes::TYPE_MISMATCH,
                format!("a value of type `unknown` cannot be used as `{target}`"),
            )
            .with_span(e.span)
            .with_help("narrow it first, e.g. with `typeof` or `instanceof`"),
        );
        error_expr(e.span)
    }

    /// Whether `from` is an `any[]` (or an array of these; or may be `null`
    /// as well) used as `target`, a type with arrays, tuples or iterables of
    /// other elements, as an `any` is: its elements are checked.
    fn any_elements_as(&self, from: Ty, target: Ty) -> bool {
        let arrays = from.non_null();
        let Some(of) = arrays.elem().filter(|_| !arrays.is_union()) else {
            return false;
        };
        let mut found = false;
        for t in target.members() {
            // (As it is, or a tuple.)
            let elem = t.elem().or_else(|| self.iterable_elem(t));
            if elem.is_some_and(Ty::is_dynamic) {
                return false;
            }
            let changes = t.elem().is_some() && !t.is_readonly_array();
            if arrays.is_readonly_array() && (changes || t.is_tuple()) {
                return false;
            }
            let of_elem = |elem| of == Ty::Any || self.any_elements_as(of, elem);
            found |= match t.tuple_fields() {
                Some(elems) => elems.into_iter().all(of_elem),
                None => elem.is_some_and(of_elem),
            };
        }
        let nullish = from.nullish_part().members().into_iter();
        found
            && nullish
                .filter(|n| n.is_nullish())
                .all(|n| target.has_member(n))
            && self.castable(target)
    }

    /// Whether `from`, a union of function types, is used as the function type
    /// `to` (either also nullable), as each of them can be.
    fn functions_as(&mut self, from: Ty, to: Ty) -> bool {
        let (functions, one) = (from.non_null(), to.non_null());
        let plain = |t: Ty| t.signature().is_some() && !t.is_structural();
        functions.is_union()
            && plain(one)
            && (from.members().into_iter()).all(|m| !m.is_nullish() || to.has_member(m))
            && (functions.members().into_iter()).all(|m| plain(m) && self.can_coerce_to(m, one))
    }

    /// Whether `from` is a subclass type of class type `to`.
    pub(crate) fn upcasts_to(&self, from: Ty, to: Ty) -> bool {
        if Self::match_array_upcast(from, to) || self.tuple_upcasts(from, to) {
            return true;
        }
        if let Some((base, want)) = to.array_ext() {
            return self.array_has(from, base, want);
        }
        if let Some((base, _)) = from.array_ext() {
            return base == to || self.upcasts_to(base, to);
        }
        // An array of numbers as an array of more types (see
        // `hir::ViewFns`).
        if let (Some(fe), Some(te)) = (from.elem(), to.elem()) {
            if !to.is_union() && Self::prim_in(fe, te) {
                return true;
            }
        }
        // An array as a `readonly` array of the same elements, or of
        // supertypes with the same representation (only reading makes
        // this covariance sound).
        if let hir::TyKind::ReadonlyArray(te) = to.kind() {
            if let Some(fe) = from.elem() {
                // (`never[]` has no elements to read.)
                return from != to && (fe == Ty::Never || self.same_repr_subtype(fe, *te));
            }
        }
        // An array as an array of supertypes (as in TypeScript): writes
        // through it are checked against the array's own element type
        // (`crate::mir::Inst::ArrayStoreCheck`).
        if let hir::TyKind::Array(te) = to.kind() {
            if let Some(fe) = from.elem() {
                // (`any[]` as `unknown[]` and back: the same values.)
                return from != to
                    && fe != *te
                    && ((fe.is_dynamic() && te.is_dynamic()) || self.store_covariant(fe, *te));
            }
        }
        match (self.class_index(from), self.class_index(to)) {
            (Some(a), Some(b)) => {
                (a != b || from != to)
                    && (self.is_subclass(a, b) || self.is_view(from, to))
                    && Self::ext_within(from, to)
            }
            _ => false,
        }
    }

    /// Whether an array or tuple of type `from` is a `base` array that has the
    /// properties `want` (see [`hir::TyKind::Ext`]), as it is.
    fn array_has(&self, from: Ty, base: Ty, want: &[(String, Ty)]) -> bool {
        let array = match from.array_ext() {
            Some((array, _)) => array,
            None => from.tuple_array().unwrap_or(from),
        };
        // (Values of any type are references, those of a tuple boxed.)
        let dynamic = |fe: Ty, te: Ty| {
            te.is_dynamic() && fe.is_reference() && (fe.is_dynamic() || self.castable(array))
        };
        // (Literals are stored as the others of their type are: `"a" | 1` as
        // `string | number`, both holding references.)
        let literals = |fe: Ty, te: Ty| {
            let within = |m: Ty| te.members().iter().any(|&t| m == t || m.lit_within(t));
            fe.is_reference() && te.is_reference() && fe.flat().members().into_iter().all(within)
        };
        let fits = match (array.elem(), base.elem()) {
            (Some(fe), Some(te)) => {
                fe.flat() == te.flat()
                    || literals(fe, te)
                    || dynamic(fe, te)
                    || self.upcasts_to(array, base)
            }
            _ => false,
        };
        if !fits {
            return false;
        }
        let elems = from.tuple_fields().unwrap_or_default();
        let least = from.tuple_required().unwrap_or_default();
        let fixed = want.iter().filter(|w| w.0.parse::<usize>().is_ok());
        let fixed = fixed.count();
        want.iter().all(|(name, ty)| {
            if name == hir::REST {
                // (Each element after the fixed ones.)
                let rest = match elems.is_empty() {
                    true => vec![from.rest_elem(fixed).or(array.elem()).unwrap_or(Ty::Error)],
                    false => elems[fixed.min(elems.len())..].to_vec(),
                };
                let of = |t: Ty| {
                    (ty.members().iter()).any(|&m| t == m || t.lit_within(m))
                        || Self::prim_in(t, *ty)
                        || self.same_repr_subtype(t, *ty)
                };
                return (rest.into_iter()).all(|t| of(t) || t.flat().members().into_iter().all(of));
            }
            let have = match name.parse::<usize>() {
                Ok(i) => elems[..least].get(i).copied().or(from.fixed_elem(i)),
                Err(_) => {
                    let own = from.array_ext().map(|e| e.1).unwrap_or_default();
                    let own = own.iter().find(|f| f.0 == *name).map(|f| f.1);
                    // (`undefined` where it does not have it.)
                    if own.is_none() && ty.has_member(Ty::Undefined) {
                        return true;
                    }
                    own
                }
            };
            have.is_some_and(|t| {
                t == *ty || Self::prim_in(t, *ty) || self.same_repr_subtype(t, *ty)
            })
        })
    }

    /// Whether tuples of type `from` are used as those of `to`, both stored
    /// as arrays, as they are: `[string, number]` as `[string, unknown]`.
    /// What is written through it is checked against the tuple's own types.
    fn tuple_upcasts(&self, from: Ty, to: Ty) -> bool {
        if from == to || !to.is_tuple() {
            return false;
        }
        let (Some(have), Some(want)) = (from.tuple_fields(), to.tuple_fields()) else {
            return false;
        };
        // (What may be missing of one may be of the other.)
        let least = |t: Ty| t.tuple_required().unwrap_or_default();
        have.len() <= want.len()
            && (least(to)..=have.len()).contains(&least(from))
            && (have.len() == want.len() || least(to) < want.len())
            && from.tuple_array().is_some()
            && to.tuple_array().is_some()
            && (have.into_iter().zip(want))
                .all(|(x, y)| Self::prim_in(x, y) || self.same_repr_subtype(x, y))
    }

    /// The array type (`target` or one of its members) that a value of
    /// `from`, an array or a tuple stored as an array, is used as without a
    /// copy: its elements are of supertypes with the same representation
    /// (subclasses, members of unions, object types of interfaces); for a
    /// mutable array, values written through it are checked against the
    /// elements' own types at run time (`crate::mir::Inst::ArrayStoreCheck`).
    ///
    /// Also the interfaces (object types) its elements are used as with
    /// their properties read by name (design doc 11.17), to open.
    pub(crate) fn array_view(&mut self, from: Ty, target: Ty) -> Option<(Ty, Vec<Ty>)> {
        // (One of `target`'s own is not another of them.)
        if target.is_union() && target.members().contains(&from) {
            return None;
        }
        let elems = match from.kind() {
            TyKind::Object(_, kind) if kind.is_array_tuple() => {
                vec![from.tuple_array()?.elem()?]
            }
            TyKind::Object(..) => {
                from.tuple_array()?;
                from.tuple_fields()?
            }
            TyKind::Array(_)
            | TyKind::ReadonlyArray(_)
            | TyKind::MatchArray(_)
            | TyKind::MatchGroups
            | TyKind::MatchIndices(_)
            | TyKind::TemplateStrings => {
                vec![from.elem().expect("array type")]
            }
            // A union of arrays and tuples stored as arrays (`["a", "b"] |
            // ["c", "d"]`): as a read-only array of all their elements.
            _ if from.is_union() => {
                let mut all = Vec::new();
                for m in from.members() {
                    match m.kind() {
                        TyKind::Array(_) | TyKind::ReadonlyArray(_) => {
                            all.push(m.elem().expect("array type"))
                        }
                        TyKind::Object(..) if m.tuple_array().is_some() => {
                            all.extend(m.tuple_fields()?)
                        }
                        _ => return None,
                    }
                }
                all
            }
            _ => return None,
        };
        let union_of_arrays = from.is_union();
        let only_read = union_of_arrays || from.is_readonly_array();
        let candidates: Vec<Ty> = target
            .members()
            .into_iter()
            .filter(|&t| {
                t != from
                    && matches!(t.kind(), TyKind::Array(_) | TyKind::ReadonlyArray(_))
                    && (!only_read || t.is_readonly_array())
            })
            .collect();
        'arrays: for arr in candidates {
            let te = arr.elem().expect("array type");
            let readonly = arr.is_readonly_array();
            // (Not some of the elements: the array holds all in one way.)
            let prims = elems.iter().filter(|&&x| x.is_prim_elem()).count();
            if !union_of_arrays && prims > 0 && prims < elems.len() && te.is_reference() {
                continue;
            }
            if !readonly && !elems.iter().all(|&x| x == te) && !Self::store_target(te) {
                continue;
            }
            let mut opened = Vec::new();
            for &x in &elems {
                if x == te || Self::prim_in(x, te) || readonly && x == Ty::Never {
                    continue;
                }
                if !self.elem_upcasts(x, te, &mut opened)
                    || (!readonly && (x.is_dynamic() || !self.castable(Ty::array(x))))
                {
                    continue 'arrays;
                }
            }
            // (The interfaces of the elements' checks.)
            if !readonly {
                for &x in &elems {
                    for m in x.members() {
                        if m.is_structural() {
                            self.iface_id(m);
                        }
                    }
                }
            }
            return Some((arr, opened));
        }
        None
    }

    /// Whether an array of numbers or booleans of type `from` is used as an
    /// array of `to`, whose values are references, as it is.
    fn prim_in(from: Ty, to: Ty) -> bool {
        from.is_prim_elem()
            && to.holds_prims()
            && (to.is_dynamic()
                || (to.members().into_iter()).any(|t| from == t || from.lit_within(t)))
    }

    /// The prelude's functions for arrays used in another way than they are
    /// stored.
    pub(crate) fn view_fns(&self) -> Option<hir::ViewFns> {
        let id = |name: &str| match self.prelude_get(name) {
            Some(crate::types::Binding::Func(id)) => Some(id),
            _ => None,
        };
        Some(hir::ViewFns {
            get: id("__viewGet")?,
            set: id("__viewSet")?,
            push: id("__viewPush")?,
            pop: id("__viewPop")?,
            boxed: id("__viewBoxed")?,
        })
    }

    /// Whether a function of type `from` may be used as one of type `to`
    /// as it is: the same parameters or supertypes of `to`'s with the
    /// same representation (see `elem_upcasts`), and the same result, a
    /// subtype with the same representation, or any where `to` returns
    /// `void`.
    fn fn_retypes(&mut self, from: Ty, to: Ty, opened: &mut Vec<Ty>) -> bool {
        let (Some((hp, hr)), Some((wp, wr))) = (from.signature(), to.signature()) else {
            return false;
        };
        if from == to
            || hp.len() != wp.len()
            || from.has_rest() != to.has_rest()
            || !(hr == wr || wr == Ty::Void || self.same_repr_subtype(hr, wr))
        {
            return false;
        }
        wp.iter()
            .zip(hp)
            .all(|(&w, &h)| w == h || self.elem_upcasts(w, h, opened))
    }

    /// Whether a function of type `from` may be one that a value of the
    /// function type `to` is.
    pub(crate) fn may_be_function(&mut self, from: Ty, to: Ty) -> bool {
        if from == to || to.is_structural() {
            return true;
        }
        self.probing += 1;
        let same = self.fn_retypes(from, to, &mut Vec::new());
        self.probing -= 1;
        same
    }

    /// Whether every value of `x` is one of `te` with the same
    /// representation, used as it is.
    /// (Or as an object type whose properties are read by name, added to
    /// `opened`; see `implicit_open`.)
    pub(crate) fn elem_upcasts(&mut self, x: Ty, te: Ty, opened: &mut Vec<Ty>) -> bool {
        self.view_as(x, te, Span::default());
        if self.same_repr_subtype(x, te) {
            return true;
        }
        let (x, targets) = (x.flat(), te.flat().members());
        // (Two unions box the same values: numbers and booleans.)
        // (Those of `unknown` too.)
        let boxed = x.is_union() && (te.is_union() || te.is_dynamic());
        if !boxed && !targets.iter().all(|t| t.is_reference()) {
            return false;
        }
        for m in x.members() {
            let fits = targets.iter().any(|&t| {
                t == m
                    || (t.is_dynamic() && (boxed || m.is_reference()))
                    || m.lit_within(t)
                    || self.upcasts_to(m, t)
                    || (t.dict_value().is_some() && self.dict_view(m, t))
                    || (t.is_structural()
                        && m.is_reference()
                        && !m.is_nullish()
                        && !crate::types::proto::is_builtin_impl(m)
                        && self.structural_mismatch(m, t) == Some(None))
            });
            if fits {
                for &t in targets.iter().filter(|t| t.is_structural()) {
                    self.note_iterable_as(m, t);
                }
                continue;
            }
            if self.no_implicit_open || !m.is_structural() {
                return false;
            }
            if let Some(more) = self.literals_fit(m, &targets) {
                opened.extend(more);
                continue;
            }
            let found = targets.iter().find_map(|&t| {
                if !t.is_structural() {
                    return None;
                }
                // (Optional properties the elements lack read by name as
                // `undefined`, as for one object, see `implicit_open`.)
                let mut missing = Vec::new();
                let mut more = Vec::new();
                (self.open_fit(m, t, &mut missing, &mut more, 0) && !more.is_empty())
                    .then_some(more)
            });
            match found {
                Some(more) => opened.extend(more),
                None => return false,
            }
        }
        true
    }

    /// Whether the object literals that array literals have as one type,
    /// `m` (`[{ x: 1 }, { y: 2 }]`, of `{ x: number | undefined; y: number |
    /// undefined }`), are each of one of `targets`, as in TypeScript, where
    /// they keep types of their own: the object types among these, whose
    /// properties are then read by name, and checked.
    fn literals_fit(&mut self, m: Ty, targets: &[Ty]) -> Option<Vec<Ty>> {
        let own = self.merged_literals.get(&m)?.clone();
        let to: Vec<Ty> = (targets.iter().copied())
            .filter(|t| t.is_structural())
            .collect();
        let mut opened = to.clone();
        let fits = own.iter().all(|&x| {
            to.iter().any(|&t| {
                let mut more = Vec::new();
                let fits = self.open_fit(x, t, &mut Vec::new(), &mut more, 0);
                if fits {
                    opened.extend(more);
                }
                fits
            })
        });
        (fits && !to.is_empty()).then_some(opened)
    }

    /// Whether writes to arrays of `te` are checked at run time (see
    /// `crate::mir::Inst::ArrayStoreCheck`), so that an array of subtypes
    /// may be used as one: not numbers.
    fn store_target(te: Ty) -> bool {
        te.is_reference() && !te.is_nullish()
    }

    /// Whether an array of `fe` may be used as an array of `te` (a
    /// supertype with the same representation): writes through it are
    /// checked at run time against `fe` (see
    /// `crate::mir::Inst::ArrayStoreCheck`), so `fe` must be checkable, and
    /// `te` a type whose arrays are checked.
    pub(crate) fn store_covariant(&self, fe: Ty, te: Ty) -> bool {
        Self::store_target(te)
            && !fe.is_dynamic()
            && self.same_repr_subtype(fe, te)
            && self.castable(Ty::array(fe))
    }

    /// Whether the extra properties of `to` (a `C & { ... }` type) are
    /// those of `from` or optional (`undefined` when absent), so that a
    /// value of `from` is one of `to`.
    pub(crate) fn ext_within(from: Ty, to: Ty) -> bool {
        let Some((_, want)) = to.ext_parts() else {
            return true;
        };
        let have = from.ext_parts().map(|p| p.1).unwrap_or_default();
        want.iter()
            .all(|(n, t)| have.iter().any(|(m, u)| m == n && u == t) || t.has_member(Ty::Undefined))
    }

    /// Whether every value of `from` is a value of `to` with the same
    /// representation: the same type, a literal of it, or references to
    /// subtypes of references (unions of references included).
    pub(crate) fn same_repr_subtype(&self, from: Ty, to: Ty) -> bool {
        if from == to || from.lit_within(to) {
            return true;
        }
        // References are `unknown` / `any` values as they are (see `coerce`).
        if matches!(to, Ty::Unknown | Ty::Any) {
            return from
                .members()
                .iter()
                .all(|m| m.is_reference() || m.is_dynamic());
        }
        // (A union stores references as they are, its other values boxed:
        // `O` is an `O | false | null` as it is.)
        let to_members = to.flat().members();
        if !to_members.iter().any(|t| t.is_reference()) {
            return false;
        }
        from.flat().members().iter().all(|&m| {
            m.is_reference()
                && to_members.iter().any(|&t| {
                    t == m
                        || m.lit_within(t)
                        || self.upcasts_to(m, t)
                        // (An object type, array or function as `object`, and
                        // `object` as `{}`: the same reference.)
                        || (t == Ty::AnyObject
                            && matches!(
                                m.kind(),
                                hir::TyKind::Object(..)
                                    | hir::TyKind::Array(_)
                                    | hir::TyKind::Dict(_)
                                    | hir::TyKind::Interface(_)
                                    | hir::TyKind::Func(..)
                                    | hir::TyKind::AnyFunction
                            ))
                        || (t == Ty::AnyObject && m.array_ext().is_some())
                        || (t == Ty::AnyFunction && m.signature().is_some())
                        || (m == Ty::AnyObject
                            && matches!(t.kind(), hir::TyKind::Object(fs, _) if fs.is_empty()))
                })
        })
    }
}
