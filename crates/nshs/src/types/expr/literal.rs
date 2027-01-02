//! Object, array and tuple literals.

use crate::{
    diagnostics::{
        codes,
        names::{getter, setter, MemberName},
        Span,
    },
    hir,
    hir::{Const, ExprKind, Lit, Ty},
    syntax::ast,
    types::{
        destructure::{e, Spreads},
        generics::TupleHint,
        hir_build::{error_expr, mk, seq},
        Binding, Checker, FnCtx,
    },
};

/// The tuple types an array literal of `n` elements may be built as where
/// `expected` is expected: a tuple type, or the tuple members of a union
/// (`[number, number] | undefined`; those of `n` elements when any).
pub(super) fn tuple_targets(expected: Option<Ty>, n: usize) -> Vec<Ty> {
    let Some(t) = expected else {
        return Vec::new();
    };
    let nonempty = |m: Ty| crate::types::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty());
    if crate::types::typeops::tuple_elems(t).is_some() {
        return if nonempty(t) { vec![t] } else { Vec::new() };
    }
    let tuples: Vec<Ty> = t.members().into_iter().filter(|&m| nonempty(m)).collect();
    // (`never[]` is the empty tuple.)
    let array = |m: &Ty| m.elem().is_some_and(|e| e != Ty::Never);
    let empty = |m: &Ty| *m == Ty::array(Ty::Never);
    if tuples.is_empty() || t.members().iter().any(array) || n == 0 && t.members().iter().any(empty)
    {
        return Vec::new();
    }
    let sized: Vec<Ty> = tuples
        .iter()
        .copied()
        .filter(|&m| {
            crate::types::typeops::tuple_elems(m)
                .is_some_and(|es| (m.tuple_required().unwrap_or(es.len())..=es.len()).contains(&n))
        })
        .collect();
    if sized.is_empty() && tuples.len() == 1 {
        tuples
    } else {
        sized
    }
}

/// The name of a spread value among the properties of a literal.
fn spread_name(span: Span) -> ast::Ident {
    let name = "...".into();
    ast::Ident { name, span }
}

/// Whether `ty` has a union of several literals of one base (`Outcome`).
pub(super) fn several_literals(ty: Ty) -> bool {
    ty.members()
        .iter()
        .any(|m| matches!(m.kind(), hir::TyKind::Literal(_, values) if values.len() > 1))
}

/// Whether a value of type `ty` that is not a fresh literal keeps its
/// literal types where none is expected: a union of several literals, or a
/// declared union of literals and other types (a property
/// `lineHeight: number | "auto"` read or spread).
pub(super) fn keeps_declared_literals(ty: Ty) -> bool {
    several_literals(ty)
        || (ty.is_union()
            && ty.members().iter().any(|m| m.is_literal())
            && ty
                .members()
                .iter()
                .any(|m| !m.is_literal() && !m.is_nullish()))
}

/// The one array type of union `t` (`T[] | null` for an optional parameter,
/// `string | T[]`, `T | RecursiveArray<T>`), else `t`: what an array
/// literal written for `t` is.
pub(crate) fn one_array_of(t: Ty) -> Ty {
    let mut arrays = t.members().into_iter().filter(|m| m.elem().is_some());
    match (arrays.next(), arrays.next()) {
        (Some(a), None) if t.is_union() => a,
        _ => t,
    }
}

impl Checker<'_> {
    /// `<El ref={x} />` with `x` a variable or a field that does not hold a
    /// function: the element's props with `ref: (node) => { x = node; }`
    /// (as nsh's JSX, which gives the node to the variable; a function is
    /// passed as it is, called with the node).
    pub(super) fn jsx_ref_assign(
        &mut self,
        ctx: &mut FnCtx,
        call: &ast::Expr,
    ) -> Option<ast::Expr> {
        let target = crate::types::closure::jsx_ref_target(call)?;
        let ast::ExprKind::Call {
            callee,
            args,
            type_args,
            optional,
        } = &call.kind
        else {
            return None;
        };
        let arg = &args[0];
        let ast::ExprKind::Object(props) = &arg.kind else {
            return None;
        };
        let i = props.iter().position(|(k, _)| k.name == "ref")?;
        let assignable = match &target.kind {
            ast::ExprKind::Ident(id) => match self.resolve_name(ctx, &id.name) {
                Some(
                    Binding::Local { mutable: true, .. } | Binding::Global { mutable: true, .. },
                ) => true,
                Some(Binding::Captured(c)) => ctx.captures[c as usize].mutable,
                _ => false,
            },
            _ => true,
        };
        if !assignable {
            return None;
        }
        let (t, _) = self.speculate(|c| c.check_expr(ctx, target, None).ty);
        if t == Ty::Error || t.is_dynamic() || t.members().iter().any(|m| self.callable_ty(*m)) {
            return None;
        }
        let span = target.span;
        let node = ast::Ident {
            name: "#node".into(),
            span,
        };
        let assign = ast::Expr {
            kind: ast::ExprKind::Assign {
                op: None,
                target: Box::new(target.clone()),
                value: Box::new(ast::Expr {
                    kind: ast::ExprKind::Ident(node.clone()),
                    span,
                }),
            },
            span,
        };
        let lambda = ast::Expr {
            kind: ast::ExprKind::Lambda(Box::new(ast::Lambda {
                name: None,
                inferred_name: None,
                params: vec![ast::Param {
                    name: node,
                    ty: None,
                    optional: false,
                    default: None,
                    rest: false,
                    pattern: None,
                    span,
                }],
                ret: None,
                body: ast::LambdaBody::Block(ast::Block {
                    stmts: vec![ast::Stmt {
                        kind: ast::StmtKind::Expr(assign),
                        span,
                    }]
                    .into(),
                    span,
                }),
                is_arrow: true,
                is_async: false,
                is_generator: false,
                span,
            })),
            span,
        };
        let mut props = props.clone();
        props[i].1 = lambda;
        Some(ast::Expr {
            kind: ast::ExprKind::Call {
                callee: callee.clone(),
                args: vec![ast::Expr {
                    kind: ast::ExprKind::Object(props),
                    span: arg.span,
                }],
                type_args: type_args.clone(),
                optional: *optional,
            },
            span: call.span,
        })
    }

    /// Pass an inferred tuple shape only to expressions contributing to the
    /// result. A concrete expected type already gives the full context.
    pub(in crate::types) fn check_tuple_result(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        expected: Option<Ty>,
        hint: Option<TupleHint>,
    ) -> hir::Expr {
        let Some(mut hint) = hint.filter(|_| expected.is_none()) else {
            return self.check_expr(ctx, expr, expected);
        };
        hint.span = expr.span;
        let saved = self.tuple_ret_hint.replace(hint);
        let value = self.check_expr(ctx, expr, None);
        self.tuple_ret_hint = saved;
        value
    }

    /// Checks an array literal as a tuple: of the tuple type expected, or
    /// (as with `as const`) of the types of its items.
    pub(crate) fn check_tuple_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let target = self.tuple_target(ctx, items, expected, span);
        let elems = target.and_then(crate::types::typeops::tuple_elems);
        let mut values: Vec<(String, hir::Expr)> = Vec::new();
        for (i, x) in items.iter().enumerate() {
            let value = match (&elems, target) {
                (Some(elems), Some(t)) => match elems.get(i) {
                    Some(&elem) => self.check_expr_coerce(ctx, x, elem),
                    None => {
                        let message = format!("type `{t}` has no property `{i}`");
                        self.error(codes::NO_PROPERTY, message, x.span);
                        self.check_expr(ctx, x, None)
                    }
                },
                _ => self.untyped_property(ctx, x, expected),
            };
            values.push((i.to_string(), value));
        }
        // (The optional elements it leaves out.)
        let mut omitted = Vec::new();
        let required = target.and_then(Ty::tuple_required);
        for (i, &elem) in elems.iter().flatten().enumerate().skip(items.len()) {
            if required.is_some_and(|n| i >= n && n < elems.iter().flatten().count()) {
                break;
            }
            if !elem.is_nullable() {
                let t = target.expect("a tuple type");
                let message = format!("property `{i}` is missing in an object of type `{t}`");
                self.error(codes::NO_PROPERTY, message, span);
            }
            let undefined = ExprKind::Const(hir::Const::Undefined);
            omitted.push(i.to_string());
            values.push((i.to_string(), mk(undefined, elem, span)));
        }
        if values.iter().any(|(_, e)| e.ty == Ty::Error) {
            return error_expr(span);
        }
        let shape = Ty::tuple(values.iter().map(|(_, e)| e.ty).collect());
        self.shape_object(target.unwrap_or(shape), values, &omitted, span)
    }

    /// The tuple type of those of `expected` an array literal of `items` is
    /// created as: the first it can be.
    fn tuple_target(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<Ty> {
        // (Of several tuples of its length, the first it is one of:
        // `["stock", "In stock"] | ["sale", "On sale"]`.)
        let targets = tuple_targets(expected, items.len());
        if targets.len() < 2 {
            return targets.first().copied();
        }
        let fits = targets.iter().copied().find(|&t| {
            let (_, d) = self.speculate(|c| c.check_tuple_literal(ctx, items, Some(t), span));
            !d.has_errors()
        });
        Some(fits.unwrap_or(targets[0]))
    }

    /// An object literal spreading a value of a union of object types
    /// (`{ ...tool, state: "done" }` for `tool: Search | Weather`): as in
    /// TypeScript, the union of the literal for each of them (`{ ...Search,
    /// state: "done" } | { ...Weather, state: "done" }`), the one for the
    /// value's type at run time. (Spreads of paths only: the value is read
    /// again to test its type.)
    pub(super) fn union_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let (v, key, ty) = props
            .iter()
            .filter(|(k, _)| k.name == "...")
            .find_map(|(_, v)| {
                let (key, ty) = self.path_of(ctx, v)?;
                let ms = ty.members();
                (ms.len() > 1
                    && ms.iter().all(|&m| {
                        m.is_structural()
                            && m.elem().is_none()
                            && m.dict_value().is_none()
                            && m.signature().is_none()
                            && self.fields_of(m).is_some()
                    }))
                .then_some((v, key, ty))
            })?;
        let mut members: Vec<(Ty, usize)> = ty
            .members()
            .into_iter()
            .map(|m| (m, self.fields_of(m).map_or(0, |f| f.len())))
            .collect();
        members.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        let mark = self.diags.len();
        let saved = ctx.narrow.get(&key).copied();
        let n = members.len();
        let mut branches = Vec::new();
        for (i, &(m, _)) in members.iter().enumerate() {
            let test = (i + 1 < n).then(|| {
                let id = self.iface_id(m);
                let x = self.check_expr(ctx, v, None);
                mk(
                    ExprKind::TypeTest {
                        expr: Box::new(x),
                        test: hir::TypeTest::Iface(id),
                    },
                    Ty::Bool,
                    v.span,
                )
            });
            ctx.narrow.insert(key.clone(), m);
            let obj = ast::Expr {
                kind: ast::ExprKind::Object(props.to_vec()),
                span,
            };
            let e = self.check_expr(ctx, &obj, expected);
            match saved {
                Some(t) => ctx.narrow.insert(key.clone(), t),
                None => ctx.narrow.remove(&key),
            };
            branches.push((test, e));
        }
        if self.has_errors_since(mark) {
            self.diags.truncate(mark);
            return None;
        }
        let u = match expected {
            Some(t) if branches.iter().all(|(_, e)| e.ty == t) => t,
            _ => Ty::union(branches.iter().map(|(_, e)| e.ty)),
        };
        let (_, last) = branches.pop()?;
        let mut acc = self.coerce(last, u);
        while let Some((test, e)) = branches.pop() {
            let then = self.coerce(e, u);
            acc = mk(
                ExprKind::Cond {
                    cond: Box::new(test.expect("a test for each but the last")),
                    then: Box::new(then),
                    else_: Box::new(acc),
                },
                u,
                span,
            );
        }
        Some(acc)
    }

    /// Checks an object literal with spread entries (`{ ...a, b: 1 }`).
    pub(crate) fn check_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // A dictionary where one is expected, or by its type (`{ ...record
        // }`).
        let spreads = self.spread_types(ctx, props.iter().map(|(k, v)| (k.name == "...", v)));
        let named = props.len() > spreads.len();
        let record = expected.is_some_and(|t| t.non_null().dict_value().is_some())
            || self.makes_record(&spreads, named, expected)
            || expected.is_some_and(|t| t.is_union() && self.spreads_for_record(ctx, t, props));
        let dynamic = expected.is_some_and(|t| t.members().into_iter().any(Ty::is_dynamic));
        let open = |m: Ty| m.is_dynamic() || m.dict_value().is_some();
        if record || dynamic && spreads.iter().flat_map(|t| t.members()).any(open) {
            let entries: Vec<ast::ObjEntry> = props
                .iter()
                .map(|(k, v)| {
                    if k.name == "..." {
                        ast::ObjEntry::Spread(v.clone())
                    } else {
                        ast::ObjEntry::Named(k.clone(), v.clone())
                    }
                })
                .collect();
            if let Some(e) = self.ordered_dict(ctx, &entries, expected, span) {
                return e;
            }
            if record {
                return self.build_dict_literal(ctx, &entries, expected, span);
            }
        }
        if spreads.contains(&Ty::Any) {
            if let Some(value) = self.any_spread(ctx, props, expected, span) {
                return value;
            }
        }
        // (A copy of an object with an index signature has it too.)
        let mut expected = expected;
        let told = expected.filter(|t| t.is_union());
        if let Some(m) = told.and_then(|t| self.spread_target(t, props)) {
            expected = Some(m);
        }
        if let ([ty], false, None) = (&spreads[..], named, expected) {
            expected = self.index_type(*ty).map(|_| *ty);
        }
        let mut stmts = Vec::new();
        let mut spreads = Spreads::default();
        let Some((plain, names)) =
            self.expand_object_spread(ctx, props, expected, &mut stmts, &mut spreads)
        else {
            return error_expr(span);
        };
        let mut value = self.object_literal(ctx, &plain, expected, span);
        self.order_properties(&mut value, &names);
        let mut ty = value.ty;
        if spreads.open && matches!(ty.kind(), hir::TyKind::Object(..)) {
            // (Its type tells that it has others: `Object.values` gives them.)
            let fields = self.fields_of(ty).unwrap_or_default();
            ty = self.indexed_object(fields, Ty::Any);
        }
        let value = self.settled(ctx, value, &spreads, ty, span);
        seq(stmts, value, ty, span)
    }

    /// Whether an object literal with spreads is, of union `t`, its record:
    /// none of the other object types has all its properties.
    fn spreads_for_record(
        &mut self,
        ctx: &mut FnCtx,
        t: Ty,
        props: &[(ast::Ident, ast::Expr)],
    ) -> bool {
        let records = (t.members().into_iter()).filter(|m| m.dict_value().is_some());
        if records.count() != 1 {
            return false;
        }
        let (plain, diags) = self.speculate(|c| {
            let (mut stmts, mut spreads) = (Vec::new(), Spreads::default());
            c.expand_object_spread(ctx, props, None, &mut stmts, &mut spreads)
        });
        match plain {
            Some((plain, _)) if !diags.has_errors() => self.literal_fits(t, &plain).is_empty(),
            _ => false,
        }
    }

    /// The types of the values that an object literal spreads (of its
    /// values, each whether it is spread).
    fn spread_types<'a>(
        &mut self,
        ctx: &mut FnCtx,
        values: impl Iterator<Item = (bool, &'a ast::Expr)>,
    ) -> Vec<Ty> {
        let spread = values.filter(|v| v.0);
        let mut of = |v: &ast::Expr| match self.path_of(ctx, v) {
            Some((_, ty)) => ty,
            None => self.speculate(|c| c.check_expr(ctx, v, None).ty).0,
        };
        spread.map(|(_, v)| of(v)).collect()
    }

    /// Whether an object literal that spreads values of the types `spreads`,
    /// `named` with other properties, is a dictionary where none but
    /// `expected` says so: as in TypeScript, it has an index signature when
    /// all of it does, and no other property is known of it.
    fn makes_record(&mut self, spreads: &[Ty], named: bool, expected: Option<Ty>) -> bool {
        let members = || (spreads.iter()).flat_map(|t| t.members());
        let record = |m: Ty| m.dict_value().is_some();
        let expected = expected.map(|t| t.members()).unwrap_or_default();
        if spreads.contains(&Ty::Any)
            || expected.iter().any(|t| t.is_structural())
            || !members().any(record)
        {
            return false;
        }
        let nothing = |m: Ty| m.is_nullish() || m == Ty::object(Vec::new()) || m == Ty::Never;
        expected.iter().any(|&t| record(t)) || !named && members().all(|m| record(m) || nothing(m))
    }

    /// `{ ...a, b: 1 }` with an `a` of type `any`: an `any`, as in
    /// TypeScript, its properties set one after the other (converted where
    /// an `expected` type has properties only `a` can give). `None` with
    /// accessors or methods using `this`.
    fn any_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let plain = |(k, v): &(ast::Ident, ast::Expr)| {
            !k.name.is_accessor() && !matches!(&v.kind, ast::ExprKind::Lambda(l) if !l.is_arrow)
        };
        if !props.iter().all(plain) {
            return None;
        }
        if let Some(t) = expected.filter(|t| !t.is_dynamic()) {
            let named: Vec<_> = props.iter().filter(|(k, _)| k.name != "...").collect();
            let missing = (self.fields_of(t.non_null()).unwrap_or_default().iter())
                .any(|f| !f.1.is_nullable() && named.iter().all(|(k, _)| k.name != f.0));
            if !missing {
                return None;
            }
        }
        let expr = |kind| ast::Expr { kind, span };
        let mut stmts = Vec::new();
        let empty = self.check_expr_coerce(ctx, &expr(ast::ExprKind::Object(Vec::new())), Ty::Any);
        let object = self.bind_temp(ctx, empty, &mut stmts);
        for (name, value) in props {
            let set = if name.name == "..." {
                let target = self.check_expr(ctx, &object, None);
                let src = self.check_expr_coerce(ctx, value, Ty::Unknown);
                let skip = mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Str), span);
                let into = crate::types::prelude::PreludeFn::SpreadInto;
                self.call_prelude_fn_hir(into, &[], vec![target, src, skip], span)
            } else {
                let target = Box::new(expr(ast::ExprKind::Member {
                    object: Box::new(object.clone()),
                    property: name.clone(),
                    optional: false,
                }));
                let value = Box::new(value.clone());
                let op = None;
                self.check_expr(
                    ctx,
                    &expr(ast::ExprKind::Assign { op, target, value }),
                    None,
                )
            };
            stmts.push(hir::Stmt::Expr(set));
        }
        let value = self.check_expr(ctx, &object, None);
        let value = match expected {
            Some(t) => self.coerce_value(ctx, value, t),
            None => value,
        };
        let ty = value.ty;
        Some(seq(stmts, value, ty, span))
    }

    pub(super) fn check_object_computed(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // (Of a union, `"live" | Record<string, R>`, its dictionary when it
        // has no other object type.)
        let is_dict_target = expected.is_some_and(|t| {
            let ms = t.non_null().members();
            ms.iter().any(|m| m.dict_value().is_some())
                && !ms
                    .iter()
                    .any(|m| m.dict_value().is_none() && m.is_structural())
        });
        if !is_dict_target {
            let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
            let mut all_static = true;
            for en in entries {
                match en {
                    ast::ObjEntry::Named(k, v) => plain.push((k.clone(), v.clone())),
                    ast::ObjEntry::Spread(v) => plain.push((spread_name(v.span), v.clone())),
                    ast::ObjEntry::Computed(k, v, kind) => match self.static_prop_key(ctx, k) {
                        Some(name) => {
                            let name = match kind {
                                ast::EntryKind::Value => name,
                                ast::EntryKind::Getter => getter(&name),
                                ast::EntryKind::Setter => setter(&name),
                            };
                            plain.push((ast::Ident { name, span: k.span }, v.clone()));
                        }
                        None => {
                            all_static = false;
                            break;
                        }
                    },
                }
            }
            if all_static {
                let expr = ast::Expr {
                    kind: ast::ExprKind::Object(plain),
                    span,
                };
                return self.check_expr(ctx, &expr, expected);
            }
        }
        if let Some(e) = self.indexed_literal(ctx, entries, expected, span) {
            return e;
        }
        if let Some(e) = self.literal_key_object(ctx, entries, expected, span) {
            return e;
        }
        if let Some(e) = self.ordered_dict(ctx, entries, expected, span) {
            return e;
        }
        if !is_dict_target && !self.computed_record(ctx, entries, expected) {
            // (`{ ...a, [k]: v }` is `{ ...a, ...{ [k]: v } }`.)
            let plain = entries.iter().map(|entry| match entry {
                ast::ObjEntry::Named(k, v) => (k.clone(), v.clone()),
                ast::ObjEntry::Spread(v) => (spread_name(v.span), v.clone()),
                ast::ObjEntry::Computed(k, v, _) => {
                    let one = ast::ExprKind::ObjectComputed(vec![entry.clone()]);
                    let expr = ast::Expr {
                        kind: one,
                        span: v.span,
                    };
                    match self.static_prop_key(ctx, k) {
                        Some(name) => (ast::Ident { name, span: k.span }, v.clone()),
                        None => (spread_name(k.span), expr),
                    }
                }
            });
            let kind = ast::ExprKind::Object(plain.collect());
            return self.check_expr(ctx, &ast::Expr { kind, span }, expected);
        }
        self.build_dict_literal(ctx, entries, expected, span)
    }

    /// Whether an object literal with properties named at run time is a
    /// dictionary where no type says so: as in TypeScript, one that spreads
    /// a value of a type without an index signature, or named properties
    /// before another value, has the properties it names only.
    fn computed_record(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
    ) -> bool {
        let object = |t: &Ty| t.is_structural() && *t != Ty::object(Vec::new());
        if expected.is_some_and(|t| t.members().iter().any(object)) {
            return false;
        }
        let spreads = entries.iter().map(|entry| match entry {
            ast::ObjEntry::Spread(v) => (true, v),
            ast::ObjEntry::Named(_, v) | ast::ObjEntry::Computed(_, v, _) => (false, v),
        });
        let spreads = self.spread_types(ctx, spreads);
        if spreads.contains(&Ty::Any) {
            return true;
        }
        let last = entries
            .iter()
            .rposition(|x| matches!(x, ast::ObjEntry::Spread(_)));
        let before = &entries[..last.unwrap_or(0)];
        let record = self.makes_record(&spreads, false, expected);
        spreads.is_empty()
            || record && !before.iter().any(|x| matches!(x, ast::ObjEntry::Named(..)))
    }

    /// An object literal with computed keys of string literal union types
    /// (`{ opacity: [0, 1], [axis]: [d, 0] }`, `axis: "translateX" |
    /// "translateY"`) where the expected type has one object type declaring
    /// all of those names (optional, or given by the other properties: `{
    /// ...p, [axis]: v }`): the object of the other properties as that
    /// type, then each such property assigned by its key's value (see
    /// `literal_key_assign`), as TypeScript allows.
    fn literal_key_object(
        &mut self,
        ctx: &mut FnCtx,
        entries: &[ast::ObjEntry],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let objs: Vec<Ty> = expected?
            .members()
            .into_iter()
            .filter(|m| m.is_structural() && m.elem().is_none() && m.dict_value().is_none())
            .collect();
        let [target] = objs[..] else {
            return None;
        };
        let fields = self.fields_of(target)?;
        let mut plain: Vec<(ast::Ident, ast::Expr)> = Vec::new();
        let mut computed: Vec<(&ast::Expr, &ast::Expr, Ty)> = Vec::new();
        // (A key naming required properties: the others give them, `{
        // ...p, [axis]: v }`.)
        let mut required = false;
        for en in entries {
            match en {
                ast::ObjEntry::Named(k, v) => plain.push((k.clone(), v.clone())),
                ast::ObjEntry::Spread(v) => plain.push((spread_name(v.span), v.clone())),
                ast::ObjEntry::Computed(_, _, ast::EntryKind::Getter | ast::EntryKind::Setter) => {
                    return None;
                }
                ast::ObjEntry::Computed(k, v, ast::EntryKind::Value) => {
                    if let Some(name) = self.static_prop_key(ctx, k) {
                        plain.push((ast::Ident { name, span: k.span }, v.clone()));
                        continue;
                    }
                    if !crate::types::defaults::simple_operand(k) {
                        return None;
                    }
                    let kt = self.key_literal_type(ctx, k);
                    let (base, values) = kt.literals()?;
                    if base != Ty::Str {
                        return None;
                    }
                    let mut ft = None;
                    for v in values {
                        let crate::hir::Lit::Str(name) = v else {
                            return None;
                        };
                        let (_, t) = fields.iter().find(|f| f.0 == name)?;
                        if ft.is_some_and(|f| f != *t) {
                            return None;
                        }
                        required |= !t.has_member(Ty::Undefined);
                        ft = Some(*t);
                    }
                    computed.push((k, v, ft?));
                }
            }
        }
        if computed.is_empty() {
            return None;
        }
        let mut stmts = Vec::new();
        let object = ast::Expr {
            kind: ast::ExprKind::Object(plain),
            span,
        };
        if required {
            let (_, d) = self.speculate(|c| c.check_expr_coerce(ctx, &object, target));
            if d.has_errors() {
                return None;
            }
        }
        let obj = self.check_expr_coerce(ctx, &object, target);
        if obj.ty == Ty::Error {
            return Some(obj);
        }
        let tmp = self.bind_temp(ctx, obj, &mut stmts);
        for (k, v, ft) in computed {
            let value = self.check_expr_coerce(ctx, v, ft);
            let value = self.bind_temp(ctx, value, &mut stmts);
            let set = self.literal_key_assign(ctx, &tmp, k, &value, span)?;
            stmts.push(hir::Stmt::Expr(set));
        }
        let value = self.check_expr(ctx, &tmp, None);
        let ty = value.ty;
        Some(seq(stmts, value, ty, span))
    }

    pub(crate) fn literal(
        &mut self,
        value: f64,
        is_int: bool,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let out_of_range = |this: &mut Self, ty: Ty| {
            this.error(
                codes::LITERAL_RANGE,
                format!("the literal `{value}` does not fit in `{ty}`"),
                span,
            );
            error_expr(span)
        };
        match expected {
            Some(Ty::I32) if is_int => {
                if value < i32::MIN as f64 || value > i32::MAX as f64 {
                    return out_of_range(self, Ty::I32);
                }
                mk(ExprKind::Const(Const::I32(value as i32)), Ty::I32, span)
            }
            Some(Ty::I64) if is_int => {
                // 2^63 is the first value that does not fit.
                if value < -9.223_372_036_854_776e18 || value >= 9.223_372_036_854_776e18 {
                    return out_of_range(self, Ty::I64);
                }
                mk(ExprKind::Const(Const::I64(value as i64)), Ty::I64, span)
            }
            Some(Ty::U8) if is_int => {
                if !(0.0..=255.0).contains(&value) {
                    return out_of_range(self, Ty::U8);
                }
                mk(ExprKind::Const(Const::U8(value as u8)), Ty::U8, span)
            }
            Some(Ty::F32) => mk(ExprKind::Const(Const::F32(value as f32)), Ty::F32, span),
            Some(Ty::F64) => mk(ExprKind::Const(Const::F64(value)), Ty::F64, span),
            _ => mk(
                ExprKind::Const(Const::F64(value)),
                Ty::lit(Lit::num(value)),
                span,
            ),
        }
    }

    /// The element types of a union of arrays, and tuples stored as arrays
    /// (`readonly A[] | [B, C]`): `A`, `B | C`.
    fn union_array_elems(ty: Ty) -> Option<Vec<Ty>> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let elem = |m: &Ty| m.elem().or_else(|| m.tuple_array()?.elem());
        members.iter().map(elem).collect()
    }

    /// The element type of such a union whose elements have one
    /// representation: `A | B | C`.
    pub(crate) fn union_array_elem(&self, ty: Ty) -> Option<Ty> {
        let elems = Self::union_array_elems(ty)?;
        let u = Ty::union(elems.iter().copied());
        (elems.iter())
            .all(|&e| self.elem_repr_within(e, u))
            .then_some(u)
    }

    /// A union of arrays and tuples whose elements have one representation as
    /// one read-only array of the union of their element types (for
    /// iterating and spreading it, as in TypeScript).
    pub(crate) fn union_arrays_as_array(&mut self, value: hir::Expr) -> hir::Expr {
        let Some(u) = self.union_array_elem(value.ty) else {
            return value;
        };
        let mut value = value;
        value.ty = Ty::readonly_array(u);
        value
    }

    /// Whether array elements of type `e` can be read as elements of type
    /// `u` (a union containing it) as they are: the same values (in a union,
    /// references as they are, numbers and booleans boxed).
    pub(crate) fn elem_repr_within(&self, e: Ty, u: Ty) -> bool {
        // (There are no elements of type `never`.)
        if e == u || e == Ty::Never {
            return true;
        }
        let um = u.members();
        if um.len() < 2 {
            return self.same_repr_subtype(e, u);
        }
        let em = e.members();
        let boxed = em.len() >= 2;
        em.iter().all(|&m| {
            (m.is_reference() || boxed)
                && um
                    .iter()
                    .any(|&t| t == m || m.lit_within(t) || self.upcasts_to(m, t))
        })
    }

    /// A tuple read as an array (to iterate or spread it): itself when it is
    /// stored as one, otherwise a new array of its elements, of their common
    /// type. Other values are returned as they are.
    pub(crate) fn tuple_as_array(&mut self, ctx: &mut FnCtx, mut value: hir::Expr) -> hir::Expr {
        if let Some(elem) = value.ty.tuple_array().and_then(Ty::elem) {
            value.ty = Ty::readonly_array(elem);
            return value;
        }
        let (Some(elems), Some(elem)) = (
            crate::types::typeops::tuple_elems(value.ty),
            crate::types::typeops::tuple_union(value.ty),
        ) else {
            return value;
        };
        let span = value.span;
        let mut stmts = Vec::new();
        let tmp = self.bind_temp(ctx, value, &mut stmts);
        let items = (0..elems.len())
            .map(|i| {
                e(
                    ast::ExprKind::Index {
                        object: Box::new(tmp.clone()),
                        index: Box::new(e(
                            ast::ExprKind::Number {
                                value: i as f64,
                                is_int: true,
                            },
                            span,
                        )),
                        optional: false,
                    },
                    span,
                )
            })
            .collect();
        let array = self.check_expr(
            ctx,
            &e(ast::ExprKind::Array(items), span),
            Some(Ty::array(elem)),
        );
        seq(stmts, array, Ty::array(elem), span)
    }

    /// The type of object literal `expr`, which `target` accepts: each
    /// property of the type its value has where `target`'s is expected
    /// (rather than `target` itself, whose objects have room for every
    /// property that a value may have).
    pub(super) fn satisfying(
        &mut self,
        ctx: &mut FnCtx,
        expr: &ast::Expr,
        target: Ty,
    ) -> Option<Ty> {
        let ast::ExprKind::Object(props) = &expr.kind else {
            return None;
        };
        let plain = |k: &ast::Ident| k.name != "..." && !k.name.contains(['#', '@']);
        if !props.iter().all(|(k, _)| plain(k)) {
            return None;
        }
        // (Of a union, the member the literal is of: `T | T[] | undefined`.)
        let members = target.members();
        if members.len() > 1 {
            return (members.into_iter())
                .filter(|m| !m.is_nullish() && m.elem().is_none())
                .find_map(|m| self.satisfying(ctx, expr, m));
        }
        let fields = match target.dict_value() {
            Some(v) => props.iter().map(|(k, _)| (k.name.clone(), v)).collect(),
            None => {
                let (_, diags) = self.speculate(|c| c.check_expr_coerce(ctx, expr, target));
                if diags.has_errors() {
                    return None;
                }
                self.fields_of(target)?
            }
        };
        let mut own = Vec::new();
        for (k, value) in props {
            let want = fields.iter().find(|f| f.0 == k.name)?.1;
            let (have, diags) = self.speculate(|c| {
                if let Some(t) = c.satisfying(ctx, value, want.without(Ty::Undefined)) {
                    return t;
                }
                let x = c.check_expr(ctx, value, Some(want));
                let ty = x.ty;
                if c.coerce(x, want).ty == Ty::Error {
                    return Ty::Error;
                }
                ty
            });
            let fits = !diags.has_errors() && have != Ty::Error;
            own.push((k.name.clone(), if fits { have } else { want }));
        }
        Some(Ty::object(own))
    }

    /// Checks `expr as const`: array literals infer exact tuple types (and
    /// nested object/array literals propagate `as const` recursively) unless an
    /// explicit non-empty array type is expected.
    pub(super) fn check_const_assert(
        &mut self,
        ctx: &mut FnCtx,
        inner: &ast::Expr,
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expects_array = expected.is_some_and(|t| {
            let n = t.non_null();
            n.elem().is_some() && n != Ty::array(Ty::Never)
        });
        match &inner.kind {
            ast::ExprKind::Array(items)
                if !expects_array
                    && !items
                        .iter()
                        .any(|x| matches!(x.kind, ast::ExprKind::Spread(_))) =>
            {
                if items.is_empty() {
                    return mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Never), span);
                }
                let wrapped = |x: &ast::Expr| ast::Expr {
                    kind: ast::ExprKind::ConstAssert(Box::new(x.clone())),
                    span: x.span,
                };
                let items: Vec<ast::Expr> = items.iter().map(wrapped).collect();
                self.check_tuple_literal(ctx, &items, expected, span)
            }
            ast::ExprKind::Object(props) => {
                // (Spread values as they are: their properties keep their
                // types, `{ ...frame(), width: 88 } as const`.)
                let wrapped: Vec<(ast::Ident, ast::Expr)> = props
                    .iter()
                    .map(|(k, v)| {
                        if k.name == "..." {
                            return (k.clone(), v.clone());
                        }
                        (
                            k.clone(),
                            ast::Expr {
                                kind: ast::ExprKind::ConstAssert(Box::new(v.clone())),
                                span: v.span,
                            },
                        )
                    })
                    .collect();
                if props.iter().any(|(k, _)| k.name == "...") {
                    let object = ast::Expr {
                        kind: ast::ExprKind::Object(wrapped),
                        span,
                    };
                    return self.check_expr(ctx, &object, expected);
                }
                self.object_literal(ctx, &wrapped, expected, span)
            }
            // (A scalar keeps its literal type, as in TypeScript.)
            _ => {
                self.keep_literals = true;
                self.check_expr(ctx, inner, expected)
            }
        }
    }

    /// `[a, ...t]` with tuples spread where a tuple is expected (`[...bezier]`
    /// for `Bezier`): the tuple of their elements.
    pub(super) fn tuple_spread_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        // Tuples spread where a tuple is expected (`[...bezier]`
        // for `Bezier`): their elements, so the result is a tuple.
        let tuple_expected = expected.is_some_and(|t| {
            t.members()
                .into_iter()
                .any(|m| crate::types::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty()))
        });
        let spreads_tuples = tuple_expected
            && items
                .iter()
                .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
            && items.iter().all(|x| match &x.kind {
                ast::ExprKind::Spread(inner) => {
                    let (t, _) = self.speculate(|c| c.check_expr(ctx, inner, None).ty);
                    crate::types::typeops::tuple_elems(t).is_some()
                }
                _ => true,
            });
        if spreads_tuples {
            let mut stmts = Vec::new();
            let mut expanded = Vec::new();
            let mut ok = true;
            for item in items {
                let ast::ExprKind::Spread(inner) = &item.kind else {
                    expanded.push(item.clone());
                    continue;
                };
                let v = self.check_expr(ctx, inner, None);
                let Some(n) = crate::types::typeops::tuple_elems(v.ty).map(|es| es.len()) else {
                    ok = false;
                    break;
                };
                let tmp = self.bind_temp(ctx, v, &mut stmts);
                for k in 0..n {
                    expanded.push(ast::Expr {
                        kind: ast::ExprKind::Index {
                            object: Box::new(tmp.clone()),
                            index: Box::new(ast::Expr {
                                kind: ast::ExprKind::Number {
                                    value: k as f64,
                                    is_int: true,
                                },
                                span: item.span,
                            }),
                            optional: false,
                        },
                        span: item.span,
                    });
                }
            }
            if ok || !stmts.is_empty() {
                let value = self.check_tuple_literal(ctx, &expanded, expected, span);
                let ty = value.ty;
                return Some(seq(stmts, value, ty, span));
            }
            // (Checked again as written.)
            let _ = stmts;
        }
        None
    }

    /// The type an array literal written for `t` is of: its one array type,
    /// or an array of what its one iterable interface gives
    /// (`Iterable<[string, string]>`).
    fn array_expected(&mut self, t: Ty) -> Ty {
        let array = one_array_of(t);
        if array.elem().is_some() {
            return array;
        }
        let mut found = Vec::new();
        for m in t.members() {
            if matches!(m.kind(), hir::TyKind::Interface(_)) && self.has_method(m, "@@iterator") {
                found.extend(self.iter_elem(m, Span::default()));
            }
        }
        match found[..] {
            [elem] => Ty::array(elem),
            _ => array,
        }
    }

    pub(super) fn array_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let tuple = self
            .tuple_ret_hint
            .filter(|h| expected.is_none() && h.span == span);
        if tuple.is_some_and(|h| h.depth == 0 && h.len == items.len() && !items.is_empty()) {
            return self.check_tuple_literal(ctx, items, None, span);
        }
        let row = tuple.and_then(|h| {
            Some(TupleHint {
                depth: h.depth.checked_sub(1)?,
                ..h
            })
        });
        let expected = expected.map(|t| self.array_expected(t));
        if expected == Some(Ty::Error) {
            // The annotation was already reported.
            for item in items {
                self.check_expr(ctx, item, None);
            }
            return error_expr(span);
        }
        // (An `any` array may be given elements of any type later.)
        let expected_elem = expected.and_then(|t| match t {
            Ty::Any => Some(Ty::Any),
            t if t.is_structural() => self.array_like_elem(t),
            t => t.elem(),
        });
        if let Some(array) = self.fixed_array_literal(ctx, items, expected, span) {
            return array;
        }
        // `[[], [0]]`: the empty ones are of the others' type.
        let empty = |x: &ast::Expr| matches!(&x.kind, ast::ExprKind::Array(xs) if xs.is_empty());
        if expected_elem.is_none() && items.iter().any(empty) {
            if let Some(other) = items.iter().find(|x| !empty(x)) {
                let (elem, _) = self.speculate(|c| c.check_expr(ctx, other, None).ty);
                if elem.elem().is_some() {
                    let array = Some(Ty::array(elem));
                    let (_, found) = self.speculate(|c| c.array_literal(ctx, items, array, span));
                    if !found.has_errors() {
                        return self.array_literal(ctx, items, array, span);
                    }
                }
            }
        }
        if items.is_empty() {
            return match expected_elem {
                Some(e) => {
                    self.elements_adapted(e);
                    mk(ExprKind::ArrayLit(Vec::new()), Ty::array(e), span)
                }
                // Where any value goes (`expect(xs).toEqual([])`; `never[]`
                // in TypeScript): an `unknown[]` (read back as `unknown[]`).
                None if self.literal_to_any || matches!(expected, Some(Ty::Unknown | Ty::Any)) => {
                    mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Unknown), span)
                }
                // (`{ list: [] }`: nothing says what is put into it.)
                None => mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Any), span),
            };
        }
        let mut out: Vec<hir::Expr> = Vec::new();
        match expected_elem {
            Some(e) => {
                for item in items {
                    out.push(self.check_expr_coerce(ctx, item, e));
                }
            }
            None => {
                // Infer: check each item with the type found so far as a
                // hint, then convert everything to the common type (as in
                // TypeScript, `[1, "a"]` is a `(number | string)[]`).
                let mut ty: Option<Ty> = None;
                // (Inside an `unknown` value, `[]` is an `unknown[]`.)
                let open = expected.filter(|t| matches!(*t, Ty::Unknown | Ty::Any));
                let mark = self.diags.len();
                for item in items {
                    let hint = ty.filter(|t| t.is_numeric()).or(open.filter(|_| {
                        matches!(
                            item.kind,
                            ast::ExprKind::Array(_) | ast::ExprKind::Object(_)
                        )
                    }));
                    let x = self.check_tuple_result(ctx, item, hint, row);
                    let x = self.storable(x);
                    ty = Some(match ty {
                        None => x.ty,
                        Some(t) => crate::types::typeops::common_type(t, x.ty),
                    });
                    out.push(x);
                }
                let t = self.reduce_subtypes(ty.expect("non-empty"));
                if t == Ty::Error {
                    return error_expr(span);
                }
                // Object literals with different properties (`[{ id: "a" },
                // { id: "b", locked: true }]`): of one object type, those
                // missing in some `T | undefined`, as TypeScript normalizes
                // them (checked again with it).
                if let Some(n) = self.normalized_array_items(items, &out) {
                    let own = self.merged_literals.entry(n).or_default();
                    for x in &out {
                        if !own.contains(&x.ty) {
                            own.push(x.ty);
                        }
                    }
                    self.diags.truncate(mark);
                    out = items
                        .iter()
                        .map(|item| self.check_expr_coerce(ctx, item, n))
                        .collect();
                    let elem = Ty::array(n);
                    return mk(ExprKind::ArrayLit(out), elem, span);
                }
                if !t.is_value() {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("arrays cannot hold `{t}` values"),
                        span,
                    );
                    return error_expr(span);
                }
                out = out.into_iter().map(|x| self.coerce(x, t)).collect();
            }
        }
        let elem = out.first().map(|x| x.ty).unwrap_or(Ty::Error);
        let elem = expected_elem.unwrap_or(elem);
        if elem == Ty::Error {
            return error_expr(span);
        }
        self.elements_adapted(elem);
        mk(ExprKind::ArrayLit(out), Ty::array(elem), span)
    }

    /// An array literal where an array type with properties is expected, `[A,
    /// ...T[]]`, the first ones of their own types: `None` when it lacks some
    /// of the elements or properties.
    pub(super) fn fixed_array_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> Option<hir::Expr> {
        let arrays = expected
            .filter(|t| t.has_ext())?
            .members()
            .into_iter()
            .filter(|t| t.elem().is_some());
        let (own, plain): (Vec<Ty>, Vec<Ty>) = arrays.partition(|t| t.array_ext().is_some());
        if let (&[t], []) = (&own[..], &plain[..]) {
            return self.fixed_array_literal_of(ctx, items, t, span);
        }
        // (Of several array types, the first it is one of, as of several
        // tuples: `[string, ...T[]] | [number, ...T[]]`.)
        let fits = own.iter().copied().find(|&t| {
            let (x, d) = self.speculate(|c| c.fixed_array_literal_of(ctx, items, t, span));
            x.is_some() && !d.has_errors()
        });
        let t = fits.or(own.first().copied().filter(|_| plain.is_empty()))?;
        self.fixed_array_literal_of(ctx, items, t, span)
    }

    /// [`Self::fixed_array_literal`] for the array type `t`.
    fn fixed_array_literal_of(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        t: Ty,
        span: Span,
    ) -> Option<hir::Expr> {
        let (array, fields) = t.array_ext()?;
        let fixed = t.fixed_elems();
        let spread = |e: &ast::Expr| matches!(e.kind, ast::ExprKind::Spread(_));
        let lacks = |f: &(String, Ty)| {
            f.0 != hir::REST && f.0.parse::<usize>().is_err() && !f.1.has_member(Ty::Undefined)
        };
        if items.len() < fixed || items[..fixed].iter().any(spread) || fields.iter().any(lacks) {
            return None;
        }
        let elem = array.elem()?;
        // (`[k, ...rest]`: as the array, its first elements checked before.)
        if items.iter().any(spread) {
            for (i, item) in items[..fixed].iter().enumerate() {
                let own = t.fixed_elem(i)?;
                let (_, d) = self.speculate(|c| c.check_expr_coerce(ctx, item, own));
                if d.has_errors() {
                    self.check_expr_coerce(ctx, item, own);
                    return Some(error_expr(span));
                }
            }
            let made = self.spread_array(ctx, items, Some(array), span);
            return Some(match made.ty == array {
                true => hir::Expr { ty: t, ..made },
                false => made,
            });
        }
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let x = match t.fixed_elem(i).or(t.rest_elem(i)) {
                Some(own) => {
                    let x = self.check_expr_coerce(ctx, item, own);
                    self.coerce(x, elem)
                }
                None => self.check_expr_coerce(ctx, item, elem),
            };
            out.push(x);
        }
        self.elements_adapted(elem);
        Some(mk(ExprKind::ArrayLit(out), t, span))
    }

    /// The normalized type of array items that are object literals with
    /// different properties (see `array_literal`).
    fn normalized_array_items(&self, items: &[ast::Expr], checked: &[hir::Expr]) -> Option<Ty> {
        if items.len() < 2 {
            return None;
        }
        // (Getters, `get count() { ... }`, are properties of their result
        // types.)
        let literal = |e: &ast::Expr| match &e.kind {
            ast::ExprKind::Object(props) => props.iter().all(|(k, _)| !k.name.is_setter()),
            _ => false,
        };
        if !items.iter().all(literal) {
            return None;
        }
        // (A literal with getters is of a class of its own: its fields.)
        let fields_of = |t: Ty| match t.kind() {
            crate::hir::TyKind::Object(fields, _) => Some(fields.clone()),
            _ => self.class_index(t).map(|c| {
                self.classes[c]
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty))
                    .collect()
            }),
        };
        let getters_as_fields = |t: Ty| match fields_of(t) {
            Some(fields) => Ty::object(
                fields
                    .into_iter()
                    .map(|(n, ft)| {
                        match (
                            n.getter_of().and_then(MemberName::method_of),
                            ft.signature(),
                        ) {
                            // (Taking `this` or nothing.)
                            (Some(p), Some((ps, r))) if ps.len() <= 1 => (p.to_string(), r),
                            _ => (n, ft),
                        }
                    })
                    .collect(),
            ),
            _ => t,
        };
        let getters = checked.iter().any(|x| getters_as_fields(x.ty) != x.ty);
        let checked: Vec<Ty> = checked.iter().map(|x| getters_as_fields(x.ty)).collect();
        let names = |t: Ty| {
            let mut v: Vec<String> = match t.kind() {
                crate::hir::TyKind::Object(f, _) => f.iter().map(|x| x.0.clone()).collect(),
                _ => Vec::new(),
            };
            v.sort();
            v
        };
        let first = *checked.first()?;
        if !getters && checked.iter().all(|&x| names(x) == names(first)) {
            return None;
        }
        let mut acc = first;
        for &x in &checked[1..] {
            if x != acc {
                acc = crate::types::typeops::normalized_objects_with(acc, x, true)?;
            }
        }
        Some(acc)
    }

    /// Union `t` without the members that are references to subclasses of
    /// other members (as in TypeScript, `[buf, new Uint8Array()]` is a
    /// `Uint8Array[]` when `Buffer` extends `Uint8Array`).
    pub(crate) fn reduce_subtypes(&self, t: Ty) -> Ty {
        if !t.is_union() {
            return t;
        }
        let members = t.members();
        let kept: Vec<Ty> = members
            .iter()
            .copied()
            .filter(|&m| {
                !(m.is_reference()
                    && !m.is_nullish()
                    && members.iter().any(|&o| o != m && self.upcasts_to(m, o)))
            })
            .collect();
        if kept.len() == members.len() {
            t
        } else {
            Ty::union(kept)
        }
    }
}
