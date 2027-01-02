//! Which properties of an object type are optional.
//!
//! `{ x?: T }` and `{ x: T | undefined }` are one type here: everything that
//! takes a value of one takes the other, in the same representation.
//! TypeScript tells them apart in what `Object.values` gives: a property that
//! is not there is not listed, so the values of a `Partial<Record<K, V>>` are
//! `V`. For that only, where a function whose result is made of `__ValueOf<O>`
//! is called, `O` is the type with the properties that the declaration of the
//! argument has as optional ([`ObjectKind::Optional`]). They are found from the
//! type as it is written there, never from the type itself, which other
//! declarations share. What is not found stays `T | undefined`.

use crate::{
    hir::{self, GlobalId, LocalId, Ty, TyKind},
    syntax::ast,
    types::{Binding, Checker, FnCtx},
};

/// A type as it is written, and where: its names mean what they do in
/// namespace `ns`, its type parameters are those of `env`.
#[derive(Clone)]
struct Written {
    te: ast::TypeExpr,
    ns: String,
    env: Vec<(String, Ty)>,
}

/// How many declarations are followed from one to the next.
const DEPTH: u32 = 16;

/// Whether the values of an object of type `ty` may have `undefined` because
/// some of its properties are optional.
fn may_be_optional(ty: Ty) -> bool {
    // (`seen`: a type may have itself inside, `{ head: number; tail: List }`.)
    fn has(ty: Ty, seen: &mut Vec<Ty>) -> bool {
        let mut of = |t: Ty| match t.kind() {
            TyKind::Object(fields, kind) if !kind.is_tuple() && !seen.contains(&t) => {
                seen.push(t);
                (fields.iter()).any(|f| f.1.has_member(Ty::Undefined) || has(f.1, seen))
            }
            _ => false,
        };
        match ty.is_union() {
            true => ty.members().into_iter().any(of),
            false => of(ty),
        }
    }
    has(ty, &mut Vec::new())
}

impl FnCtx {
    /// Notes that `local`, of type `ty`, is declared with type `te`.
    #[inline]
    pub(crate) fn note_written(&mut self, local: LocalId, te: Option<&ast::TypeExpr>, ty: Ty) {
        // (Most are no objects.)
        if matches!(ty.kind(), TyKind::Object(..) | TyKind::Union(_)) {
            if let Some(te) = te.filter(|_| may_be_optional(ty)) {
                self.written.insert(local, te.clone());
            }
        }
    }
}

impl Checker<'_> {
    /// Type argument `o`, inferred from argument `arg` of a function that
    /// gives `ret`, with the properties that are optional where `arg` is
    /// declared.
    pub(crate) fn with_optional(
        &mut self,
        ctx: &mut FnCtx,
        ret: Option<&ast::TypeExpr>,
        arg: &ast::Expr,
        o: Ty,
    ) -> Ty {
        // (Known already in `Object.values` itself, which calls `entries`.)
        let TyKind::Object(fields, hir::ObjectKind::Object) = o.kind() else {
            return o;
        };
        if !may_be_optional(o) || !ret.is_some_and(gives_values) {
            return o;
        }
        let (optional, _) = self.speculate(|c| {
            let written = c.written_of(ctx, arg, DEPTH)?;
            // (The type the argument has, not one of a name hidden here.)
            let ty = c.at(&written, |c, te| c.resolve_type(te));
            (ty.non_null() == o).then(|| c.optional_of(&written, fields, DEPTH))
        });
        match optional {
            Some(names) => Ty::optional_object(fields.clone(), &names),
            None => o,
        }
    }

    /// Calls `f` where type `w` is written.
    fn at<R>(&mut self, w: &Written, f: impl FnOnce(&mut Self, &ast::TypeExpr) -> R) -> R {
        self.with_ns(w.ns.clone(), |c| c.with_type_env(&w.env, |c| f(c, &w.te)))
    }

    /// The type `e` is declared with.
    fn written_of(&mut self, ctx: &mut FnCtx, e: &ast::Expr, depth: u32) -> Option<Written> {
        let depth = depth.checked_sub(1)?;
        match &e.kind {
            ast::ExprKind::Ident(id) => self.written_of_name(ctx, &id.name),
            ast::ExprKind::NonNull(x) => self.written_of(ctx, x, depth),
            ast::ExprKind::As { ty, .. } => Some(self.written_here(ty)),
            ast::ExprKind::Member {
                object, property, ..
            } => {
                let of = self.check_expr(ctx, object, None).ty.non_null();
                match self.property_of_type(of, &property.name, depth) {
                    Some(w) => Some(w),
                    None => {
                        let object = self.written_of(ctx, object, depth)?;
                        self.declared_property(&object, &property.name, depth)
                    }
                }
            }
            _ => None,
        }
    }

    fn written_here(&self, te: &ast::TypeExpr) -> Written {
        Written {
            te: te.clone(),
            ns: self.ns.clone(),
            env: Vec::new(),
        }
    }

    fn written_of_name(&mut self, ctx: &FnCtx, name: &str) -> Option<Written> {
        // (A closure's variables, then those of the functions it is in.)
        let around = self.outer.iter().rev();
        for f in std::iter::once(ctx).chain(around) {
            match f.scopes.iter().rev().find_map(|s| s.get(name)) {
                Some(Binding::Local { id, .. }) => {
                    let te = f.written.get(id)?;
                    return Some(self.written_here(te));
                }
                Some(Binding::Captured(_)) | None if f.is_lambda => {}
                Some(_) => return None,
                None => break,
            }
        }
        match self.module_get(name)? {
            Binding::Global { id, .. } => self.written_of_global(id),
            _ => None,
        }
    }

    fn written_of_global(&self, id: GlobalId) -> Option<Written> {
        let item = self.let_globals.iter().find(|g| *g.1 == id).map(|g| *g.0)?;
        let module = self.module;
        let ast::Item::Stmt(stmt) = &module.items[item] else {
            return None;
        };
        let ast::StmtKind::Let { ty: Some(te), .. } = &stmt.kind else {
            return None;
        };
        Some(Written {
            te: te.clone(),
            ns: self.item_ns(item),
            env: Vec::new(),
        })
    }

    /// The type property `name` of interface or class type `of` is declared
    /// with.
    fn property_of_type(&mut self, of: Ty, name: &str, depth: u32) -> Option<Written> {
        let depth = depth.checked_sub(1)?;
        if let Some(i) = self.iface_index(of) {
            let info = &self.ifaces[i];
            let (sigs, extends, env) = (
                info.sigs.clone(),
                info.extends.clone(),
                info.type_args.clone(),
            );
            let ns = self.iface_ns(i);
            if let Some(te) = property_sig(&sigs, name) {
                let te = te.clone();
                return Some(Written { te, ns, env });
            }
            return extends.iter().find_map(|(base, args)| {
                let te = match args.is_empty() {
                    true => ast::TypeExpr::Named(base.clone()),
                    false => ast::TypeExpr::Generic {
                        name: base.clone(),
                        args: args.clone(),
                        span: base.span,
                    },
                };
                let base = Written {
                    te,
                    ns: ns.clone(),
                    env: env.clone(),
                };
                let ty = self.at(&base, |c, te| c.resolve_type(te));
                (self.property_of_type(ty, name, depth))
                    .or_else(|| self.declared_property(&base, name, depth))
            });
        }
        let mut class = self.class_index(of)?;
        loop {
            if self.classes[class].anonymous {
                return None;
            }
            let mut fields = self.class_decl(class).fields.iter();
            if let Some(f) = fields.find(|f| f.name.name == name && !f.is_static) {
                return Some(Written {
                    te: f.ty.clone()?,
                    ns: self.class_ns(class),
                    env: self.classes[class].type_args.clone(),
                });
            }
            class = self.classes[class].parent?;
        }
    }

    /// What `w` stands for when it is an alias.
    fn written_alias(&mut self, w: &Written) -> Option<Written> {
        let (name, args) = match &w.te {
            ast::TypeExpr::Named(id) => (id, &[][..]),
            ast::TypeExpr::Generic { name, args, .. } => (name, &args[..]),
            _ => return None,
        };
        let binding = self.at(w, |c, _| match c.type_param(&name.name) {
            Some(_) => None,
            None => c.type_get(&name.name),
        });
        let Some(Binding::Alias(item)) = binding else {
            return None;
        };
        let module = self.module;
        let ast::Item::TypeAlias {
            ty, type_params, ..
        } = &module.items[item]
        else {
            return None;
        };
        if type_params.len() != args.len() {
            return None;
        }
        let env = (type_params.iter().zip(args))
            .map(|(p, a)| (p.name.name.clone(), self.at(w, |c, _| c.resolve_type(a))))
            .collect();
        Some(Written {
            te: ty.clone(),
            ns: self.item_ns(item),
            env,
        })
    }

    /// The argument of built-in `w`, `Readonly<X>`, whose properties are
    /// those of `X`, and whether they are optional as there.
    fn argument_of(&mut self, w: &Written) -> Option<(String, Written)> {
        let ast::TypeExpr::Generic { name, args, .. } = &w.te else {
            return None;
        };
        let known = matches!(
            name.name.as_str(),
            "Partial" | "Required" | "Readonly" | "Pick" | "Omit" | ast::DEFINITE_TYPE
        );
        let own = self.at(w, |c, _| c.type_get(&name.name).is_some());
        let te = args.first().filter(|_| known && !own)?.clone();
        Some((name.name.clone(), Written { te, ..w.clone() }))
    }

    /// The names of `fields`, the properties of type `w`, that are optional.
    fn optional_of(&mut self, w: &Written, fields: &[(String, Ty)], depth: u32) -> Vec<String> {
        let Some(depth) = depth.checked_sub(1) else {
            return Vec::new();
        };
        if let Some(alias) = self.written_alias(w) {
            return self.optional_of(&alias, fields, depth);
        }
        let all = || fields.iter().map(|f| f.0.clone()).collect();
        if let Some((name, of)) = self.argument_of(w) {
            return match name.as_str() {
                "Partial" => all(),
                "Required" => Vec::new(),
                _ => self.optional_of(&of, fields, depth),
            };
        }
        match &w.te {
            ast::TypeExpr::Object(members, _) => (members.iter())
                .filter_map(|m| match m {
                    ast::MemberSig::Property {
                        name,
                        optional: true,
                        ..
                    } => Some(name.name.clone()),
                    _ => None,
                })
                .collect(),
            ast::TypeExpr::Mapped {
                optional: Some(true),
                ..
            } => all(),
            ast::TypeExpr::Union(..) => match self.one_member(w) {
                Some(one) => self.optional_of(&one, fields, depth),
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The type property `name` of type `w` is declared with.
    fn declared_property(&mut self, w: &Written, name: &str, depth: u32) -> Option<Written> {
        let depth = depth.checked_sub(1)?;
        if let Some(alias) = self.written_alias(w) {
            return self.declared_property(&alias, name, depth);
        }
        if let Some((_, of)) = self.argument_of(w) {
            return self.declared_property(&of, name, depth);
        }
        match &w.te {
            ast::TypeExpr::Object(members, _) => Some(Written {
                te: property_sig(members, name)?.clone(),
                ..w.clone()
            }),
            ast::TypeExpr::Union(..) => {
                let one = self.one_member(w)?;
                self.declared_property(&one, name, depth)
            }
            _ => {
                let ty = self.at(w, |c, te| c.resolve_type(te));
                self.property_of_type(ty.non_null(), name, depth)
            }
        }
    }

    /// The one member of union `w` that is not `null` or `undefined`.
    fn one_member(&mut self, w: &Written) -> Option<Written> {
        let ast::TypeExpr::Union(members, _) = &w.te else {
            return None;
        };
        let mut rest = (members.iter())
            .filter(|m| !self.at(w, |c, _| c.resolve_type(m)).is_nullish())
            .cloned()
            .collect::<Vec<_>>();
        let te = rest.pop().filter(|_| rest.is_empty())?;
        Some(Written { te, ..w.clone() })
    }
}

/// Whether a result of type `te` has the values of a type argument.
fn gives_values(te: &ast::TypeExpr) -> bool {
    match te {
        ast::TypeExpr::Generic { name, args, .. } => {
            name.name == "__ValueOf" || args.iter().any(gives_values)
        }
        ast::TypeExpr::Array(e, _) | ast::TypeExpr::ReadonlyArray(e, _) => gives_values(e),
        ast::TypeExpr::Tuple(elems, _) => elems.iter().any(|e| gives_values(e.ty())),
        _ => false,
    }
}

/// The type of property `name` in `sigs`.
fn property_sig<'s>(sigs: &'s [ast::MemberSig], name: &str) -> Option<&'s ast::TypeExpr> {
    sigs.iter().find_map(|s| match s {
        ast::MemberSig::Property { name: n, ty, .. } if n.name == name => Some(ty),
        _ => None,
    })
}
