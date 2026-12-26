//! Object, array and tuple literals.

use tsl_diagnostics::{codes, names::MemberName, Diagnostic, Span};
use tsl_hir as hir;
use tsl_hir::{Const, ExprKind, Lit, Ty};
use tsl_syntax::ast;

use crate::{
    destructure::e,
    hir_build::{error_expr, mk, seq},
    Binding, Checker, FnCtx,
};

/// The tuple types an array literal of `n` elements may be built as where
/// `expected` is expected: a tuple type, or the tuple members of a union
/// (`[number, number] | undefined`; those of `n` elements when any).
pub(super) fn tuple_targets(expected: Option<Ty>, n: usize) -> Vec<Ty> {
    let Some(t) = expected else {
        return Vec::new();
    };
    let nonempty = |m: Ty| crate::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty());
    if crate::typeops::tuple_elems(t).is_some() {
        return if nonempty(t) { vec![t] } else { Vec::new() };
    }
    let tuples: Vec<Ty> = t.members().into_iter().filter(|&m| nonempty(m)).collect();
    if tuples.is_empty() || t.members().iter().any(|m| m.elem().is_some()) {
        return Vec::new();
    }
    let sized: Vec<Ty> = tuples
        .iter()
        .copied()
        .filter(|&m| crate::typeops::tuple_elems(m).is_some_and(|es| es.len() == n))
        .collect();
    if sized.is_empty() && tuples.len() == 1 {
        tuples
    } else {
        sized
    }
}

/// Whether `ty` has a union of several literals of one base (`Outcome`).
pub(super) fn several_literals(ty: Ty) -> bool {
    ty.members()
        .iter()
        .any(|m| m.literals().is_some_and(|(_, v)| v.len() > 1))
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
        let target = crate::closure::jsx_ref_target(call)?;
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

    /// Checks an array literal whose expected type is a tuple (as an object
    /// literal with index keys).
    pub(crate) fn check_tuple_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let props: Vec<(ast::Ident, ast::Expr)> = items
            .iter()
            .enumerate()
            .map(|(i, x)| {
                (
                    ast::Ident {
                        name: i.to_string(),
                        span: x.span,
                    },
                    x.clone(),
                )
            })
            .collect();
        self.object_literal(ctx, &props, expected, span)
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
    pub(super) fn check_object_spread(
        &mut self,
        ctx: &mut FnCtx,
        props: &[(ast::Ident, ast::Expr)],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        // If expected type is a dictionary or any spread operand is a
        // dictionary (`Record<string, V>`), build a dictionary literal.
        let is_dict_target = expected.is_some_and(|t| t.non_null().dict_value().is_some());
        let has_dict_spread = is_dict_target
            || props.iter().any(|(k, v)| {
                k.name == "..."
                    && self
                        .path_of(ctx, v)
                        .is_some_and(|(_, t)| t.non_null().dict_value().is_some())
            });
        if has_dict_spread {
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
            return self.build_dict_literal(ctx, &entries, expected, span);
        }
        let mut stmts = Vec::new();
        let mut dynamic = Vec::new();
        let Some(plain) = self.expand_object_spread(ctx, props, expected, &mut stmts, &mut dynamic)
        else {
            return error_expr(span);
        };
        let value = self.object_literal(ctx, &plain, expected, span);
        let ty = value.ty;
        // The spreads of values of unknown properties: copied into the
        // object once created (declared fields converted when written).
        let value = if dynamic.is_empty() || ty == Ty::Error {
            value
        } else {
            let obj = self.bind_temp(ctx, value, &mut stmts);
            let target = self.check_expr(ctx, &obj, None);
            for d in dynamic {
                let src = self.check_expr(ctx, &d.src, None);
                let skip = mk(
                    ExprKind::ArrayLit(
                        d.skip
                            .iter()
                            .map(|k| mk(ExprKind::Const(hir::Const::Str(k.clone())), Ty::Str, span))
                            .collect(),
                    ),
                    Ty::array(Ty::Str),
                    span,
                );
                let target = self.coerce(target.clone(), Ty::Any);
                let src = self.coerce(src, Ty::Unknown);
                let call = self.call_prelude_fn_hir(
                    crate::prelude::PreludeFn::SpreadInto,
                    &[],
                    vec![target, src, skip],
                    span,
                );
                stmts.push(hir::Stmt::Expr(call));
            }
            self.check_expr(ctx, &obj, None)
        };
        seq(stmts, value, ty, span)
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
                    ast::ObjEntry::Spread(v) => {
                        if self
                            .path_of(ctx, v)
                            .is_some_and(|(_, t)| t.non_null().dict_value().is_some())
                        {
                            all_static = false;
                            break;
                        }
                        plain.push((
                            ast::Ident {
                                name: "...".into(),
                                span: v.span,
                            },
                            v.clone(),
                        ));
                    }
                    ast::ObjEntry::Computed(k, v) => match self.static_prop_key(ctx, k) {
                        Some(name) => plain.push((ast::Ident { name, span: k.span }, v.clone())),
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
        if let Some(e) = self.literal_key_object(ctx, entries, expected, span) {
            return e;
        }
        self.build_dict_literal(ctx, entries, expected, span)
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
                ast::ObjEntry::Spread(v) => plain.push((
                    ast::Ident {
                        name: "...".into(),
                        span: v.span,
                    },
                    v.clone(),
                )),
                ast::ObjEntry::Computed(k, v) => {
                    if let Some(name) = self.static_prop_key(ctx, k) {
                        plain.push((ast::Ident { name, span: k.span }, v.clone()));
                        continue;
                    }
                    if !crate::defaults::simple_operand(k) {
                        return None;
                    }
                    let kt = self.key_literal_type(ctx, k);
                    let (base, values) = kt.literals()?;
                    if base != Ty::Str {
                        return None;
                    }
                    let mut ft = None;
                    for v in values {
                        let tsl_hir::Lit::Str(name) = v else {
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

    /// The element type of a union of array types (`readonly A[] | B[]`):
    /// `A | B`.
    pub(crate) fn union_array_elem(ty: Ty) -> Option<Ty> {
        let members = ty.members();
        if members.len() < 2 {
            return None;
        }
        let elems: Option<Vec<Ty>> = members.iter().map(|m| m.elem()).collect();
        Some(Ty::union(elems?))
    }

    /// A union of array types whose elements have one representation as
    /// one read-only array of the union of their element types (for
    /// iterating and spreading it, as in TypeScript).
    pub(crate) fn union_arrays_as_array(&mut self, value: hir::Expr) -> hir::Expr {
        let Some(u) = Self::union_array_elem(value.ty) else {
            return value;
        };
        let elems: Vec<Ty> = value.ty.members().iter().filter_map(|m| m.elem()).collect();
        if !elems.iter().all(|&e| self.elem_repr_within(e, u)) {
            return value;
        }
        let mut value = value;
        value.ty = Ty::readonly_array(u);
        value
    }

    /// Whether array elements of type `e` can be read as elements of type
    /// `u` (a union containing it) as they are: the same values (in a union,
    /// references as they are, numbers and booleans boxed).
    pub(crate) fn elem_repr_within(&self, e: Ty, u: Ty) -> bool {
        if e == u {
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

    /// A tuple read as an array (to iterate or spread it): a new array of
    /// its elements, of their common type. Other values are returned as
    /// they are.
    pub(crate) fn tuple_as_array(&mut self, ctx: &mut FnCtx, value: hir::Expr) -> hir::Expr {
        let (Some(elems), Some(elem)) = (
            crate::typeops::tuple_elems(value.ty),
            crate::typeops::tuple_union(value.ty),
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
                let props: Vec<(ast::Ident, ast::Expr)> = items
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let wrapped = ast::Expr {
                            kind: ast::ExprKind::ConstAssert(Box::new(x.clone())),
                            span: x.span,
                        };
                        (
                            ast::Ident {
                                name: i.to_string(),
                                span: x.span,
                            },
                            wrapped,
                        )
                    })
                    .collect();
                self.object_literal(ctx, &props, expected, span)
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
                .any(|m| crate::typeops::tuple_elems(m).is_some_and(|es| !es.is_empty()))
        });
        let spreads_tuples = tuple_expected
            && items
                .iter()
                .any(|x| matches!(x.kind, ast::ExprKind::Spread(_)))
            && items.iter().all(|x| match &x.kind {
                ast::ExprKind::Spread(inner) => {
                    let (t, _) = self.speculate(|c| c.check_expr(ctx, inner, None).ty);
                    crate::typeops::tuple_elems(t).is_some()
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
                let Some(n) = crate::typeops::tuple_elems(v.ty).map(|es| es.len()) else {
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

    pub(super) fn array_literal(
        &mut self,
        ctx: &mut FnCtx,
        items: &[ast::Expr],
        expected: Option<Ty>,
        span: Span,
    ) -> hir::Expr {
        let expected = expected.map(one_array_of);
        if expected == Some(Ty::Error) {
            // The annotation was already reported.
            for item in items {
                self.check_expr(ctx, item, None);
            }
            return error_expr(span);
        }
        let expected_elem = expected.and_then(|t| t.elem());
        if items.is_empty() {
            return match expected_elem {
                Some(e) => mk(ExprKind::ArrayLit(Vec::new()), Ty::array(e), span),
                // Where any value goes (`expect(xs).toEqual([])`; `never[]`
                // in TypeScript): an `unknown[]` (read back as `unknown[]`).
                None if matches!(expected, Some(Ty::Unknown | Ty::Any)) => {
                    mk(ExprKind::ArrayLit(Vec::new()), Ty::array(Ty::Unknown), span)
                }
                None => {
                    self.diags.push(
                        Diagnostic::error(
                            codes::CANNOT_INFER,
                            "cannot infer the element type of an empty array",
                        )
                        .with_span(span)
                        .with_help(
                            "add a type annotation (`let a: number[] = [];`), or put values into the array later in the same block (`a.push(x)`)",
                        ),
                    );
                    error_expr(span)
                }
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
                for item in items {
                    let hint = ty.filter(|t| t.is_numeric()).or(open.filter(|_| {
                        matches!(
                            item.kind,
                            ast::ExprKind::Array(_) | ast::ExprKind::Object(_)
                        )
                    }));
                    let x = self.check_expr(ctx, item, hint);
                    ty = Some(match ty {
                        None => x.ty,
                        Some(t) => crate::typeops::common_type(t, x.ty),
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
        mk(ExprKind::ArrayLit(out), Ty::array(elem), span)
    }

    /// The normalized type of array items that are object literals of
    /// simple values with different properties (see `array_literal`).
    fn normalized_array_items(&self, items: &[ast::Expr], checked: &[hir::Expr]) -> Option<Ty> {
        if items.len() < 2 {
            return None;
        }
        // (Getters, `get count() { ... }`, are properties of their result
        // types.)
        let simple = |e: &ast::Expr| match &e.kind {
            ast::ExprKind::Object(props) => props.iter().all(|(k, v)| {
                k.name.is_getter()
                    || (k.name != "..."
                        && !k.name.is_setter()
                        && crate::defaults::simple_operand(v))
            }),
            _ => false,
        };
        if !items.iter().all(simple) {
            return None;
        }
        // (A literal with getters is of a class of its own: its fields.)
        let fields_of = |t: Ty| match t.kind() {
            tsl_hir::TyKind::Object(fields) => Some(fields),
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
                tsl_hir::TyKind::Object(f) => f.into_iter().map(|x| x.0).collect(),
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
                acc = crate::typeops::normalized_objects_with(acc, x, true)?;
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
