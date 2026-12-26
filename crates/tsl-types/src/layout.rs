//! Layouts of object literals taken from the interfaces they are used as.

use tsl_diagnostics::{
    map::HashMap,
    names::{getter, MemberName},
    Diagnostics, Span,
};
use tsl_hir as hir;
use tsl_hir::Ty;
use tsl_syntax::ast;

use super::{closure, Binding, Checker, FnCtx};

/// When an object literal constant notes the layout it would need for what
/// it is used as (`note_literal_layout`), for the next check.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteLayouts {
    Never,
    /// When it does not convert.
    Failing,
    /// Also when it would convert only by having its properties read by
    /// name, which is slower: left unconverted.
    ByName,
}

/// Whether the diagnostics of a check with literal layouts (`after`) have
/// fewer errors than those without (`before`) and none at a new place.
pub(super) fn layouts_help(before: &Diagnostics, after: &Diagnostics) -> bool {
    // (By code and place: the same problem may read differently, the
    // members of union types being listed in the order created.)
    let places: tsl_diagnostics::map::HashSet<_> =
        before.iter().map(|d| (d.code, d.span)).collect();
    let errors = |d: &Diagnostics| {
        d.iter()
            .filter(|d| d.severity == tsl_diagnostics::Severity::Error)
            .count()
    };
    !after.iter().any(|d| {
        d.severity == tsl_diagnostics::Severity::Error && !places.contains(&(d.code, d.span))
    }) && errors(after) < errors(before)
}

/// The prefix of a layout given as an interface's name followed (after
/// `\u{2}`) by the handle of an object type of the constant's other
/// properties and (after another) the names of the interface's it has,
/// separated by `\u{3}` (see `extra_fields`).
const EXT_LAYOUT: &str = "\u{1}ext:";

/// The layout of each object literal constant from what it was used as:
/// one interface (constants used as several are left as they are).
pub(super) fn literal_layouts(found: Vec<(Span, String)>) -> HashMap<Span, String> {
    let mut out: HashMap<Span, Option<String>> = HashMap::default();
    for (span, name) in found {
        match out.get_mut(&span) {
            None => {
                out.insert(span, Some(name));
            }
            Some(Some(n)) if *n == name => {}
            Some(slot) => *slot = None,
        }
    }
    out.into_iter().filter_map(|(s, n)| Some((s, n?))).collect()
}

/// The object literal an initializer is (through `as const`).
pub(super) fn object_literal_init(init: &ast::Expr) -> Option<&ast::Expr> {
    match &init.kind {
        ast::ExprKind::Object(_) | ast::ExprKind::ObjectComputed(_) => Some(init),
        ast::ExprKind::ConstAssert(inner) => object_literal_init(inner),
        _ => None,
    }
}

impl<'a> Checker<'a> {
    /// The interface type an object literal constant's statement `span` is
    /// to be created as (see `literal_layouts`).
    pub(super) fn layout_hint(&mut self, span: Span) -> Option<Ty> {
        let name = self.layout_hints.get(&span)?.clone();
        self.resolve_layout_name(&name)
    }

    /// An interface by its qualified name (`#m1.OpenOptions`).
    pub(super) fn resolve_layout_name(&mut self, name: &str) -> Option<Ty> {
        // An interface's properties and others (`{ ...I, platform: string }`).
        if let Some(rest) = name.strip_prefix(EXT_LAYOUT) {
            let (iface, rest) = rest.split_once('\u{2}')?;
            let (raw, has) = rest.split_once('\u{2}')?;
            let has: Vec<&str> = has.split('\u{3}').collect();
            let base = self.resolve_layout_name(iface)?;
            let extra = Ty::from_raw(raw.parse().ok()?);
            let hir::TyKind::Object(extra) = extra.kind() else {
                return None;
            };
            let members = self.members_of(base)?;
            // (Those it has, of values: `nodes: Record<string, string>`
            // for `nodes?: Record<string, string> | null`.)
            let given = |n: &str, t: Ty| {
                if has.contains(&n) && t.non_null() != Ty::Never {
                    t.non_null()
                } else {
                    t
                }
            };
            let mut fields: Vec<(String, Ty)> = members
                .fields
                .iter()
                .map(|f| (f.0.clone(), given(&f.0, f.1)))
                .collect();
            for (n, ps, r) in &members.methods {
                if let Some(p) = n.getter_of().filter(|_| ps.is_empty()) {
                    fields.push((p.to_string(), given(p, *r)));
                } else if !n.is_setter() {
                    return None;
                }
            }
            fields.extend(extra);
            return Some(Ty::object(fields));
        }
        let saved = std::mem::take(&mut self.ns);
        let b = self.type_get(name);
        self.ns = saved;
        match b? {
            Binding::Interface(i) if self.ifaces[i].type_params.is_empty() => {
                Some(self.ifaces[i].ty)
            }
            _ => None,
        }
    }

    /// `value` (the identifier `e`) did not convert to `target`: when it is
    /// an object literal constant and `target` (or one member of it) a named
    /// interface, the layout that constant would need.
    pub(crate) fn note_literal_layout(&mut self, ctx: &FnCtx, e: &ast::Expr, target: Ty) {
        let ast::ExprKind::Ident(id) = &e.kind else {
            return;
        };
        if self.note_layouts == NoteLayouts::Never {
            return;
        }
        let Some((own, span)) = self.literal_const(ctx, &id.name) else {
            return;
        };
        let named: Vec<usize> = target
            .members()
            .into_iter()
            .filter_map(|m| {
                self.iface_index(m).filter(|&i| {
                    let i = &self.ifaces[i];
                    i.template.is_none()
                        && i.type_params.is_empty()
                        && !i.name.starts_with('{')
                        && !i.name.contains(" & ")
                })
            })
            .collect();
        if let [i] = named[..] {
            // (With the properties it has that the interface does not, in
            // its layout too: `{ platform: "macos", width: 1200 }` for
            // `OpenOptions` without `platform`.)
            let iface_ty = self.ifaces[i].ty;
            let iname = self.ifaces[i].name.clone();
            let layout = |c: &mut Self, own: Option<Ty>| match own
                .and_then(|t| c.extra_fields(t, iface_ty).map(|x| (t, x)))
            {
                Some((t, x)) => {
                    // (The properties it has of values, when the interface
                    // can be read by name; otherwise of the interface's
                    // types, for it to be one as it is.)
                    let readable = c.members_of(iface_ty).is_some_and(|m| {
                        m.fields.iter().all(|f| c.castable(f.1))
                            && m.methods
                                .iter()
                                .filter(|x| x.0.is_getter())
                                .all(|x| c.castable(x.2))
                    });
                    let has = match t.kind() {
                        _ if !readable => String::new(),
                        hir::TyKind::Object(fs) => fs
                            .into_iter()
                            .map(|f| f.0)
                            .collect::<Vec<_>>()
                            .join("\u{3}"),
                        _ => String::new(),
                    };
                    format!("{EXT_LAYOUT}{iname}\u{2}{}\u{2}{has}", x.to_raw())
                }
                None => iname.clone(),
            };
            let name = layout(self, own);
            // (The constants it spreads in the same layout, for what they
            // give it: `{ ...base, nodes: { … } }`.)
            for n in self.literal_spreads.get(&span).cloned().unwrap_or_default() {
                if let Some((o, s)) = self.literal_const(ctx, &n) {
                    let l = layout(self, o);
                    self.found_layouts.push((s, l));
                }
            }
            self.found_layouts.push((span, name));
        }
    }

    /// The type and place of the object literal constant `name` (as
    /// `note_literal_layout` sees it).
    fn literal_const(&self, ctx: &FnCtx, name: &str) -> Option<(Option<Ty>, Span)> {
        let binding = self.lookup(ctx, name).or_else(|| {
            ctx.captures
                .iter()
                .position(|c| c.name == name)
                .map(|i| Binding::Captured(i as u32))
        });
        let own = match binding {
            Some(Binding::Local { id, .. }) => Some(ctx.locals[id.0 as usize].ty),
            Some(Binding::Global { id, .. }) => self.globals[id.0 as usize].ty,
            Some(Binding::Captured(i)) => ctx.captures.get(i as usize).map(|c| c.ty),
            _ => None,
        };
        let span = match binding {
            Some(Binding::Local { id, .. }) => ctx.literal_locals.get(&id).copied(),
            Some(Binding::Global { id, .. }) => self.literal_globals.get(&id).copied(),
            // A local of an enclosing function, through the captures.
            Some(Binding::Captured(i)) => {
                let mut source = ctx.captures.get(i as usize).map(|c| c.source);
                let mut level = self.outer.len();
                let mut found = None;
                while let (Some(src), Some(l)) = (source.take(), level.checked_sub(1)) {
                    level = l;
                    let outer = &self.outer[l];
                    match src {
                        closure::CaptureSource::Local(id) => {
                            found = outer.literal_locals.get(&id).copied();
                        }
                        closure::CaptureSource::Capture(j) => {
                            source = outer.captures.get(j as usize).map(|c| c.source);
                        }
                    }
                }
                found
            }
            _ => None,
        };
        Some((own, span?))
    }

    /// Notes the constants object literal constant `span` (initialized
    /// with `init`) spreads, for their layouts (see `note_literal_layout`).
    pub(super) fn note_literal_spreads(&mut self, span: Span, init: Option<&ast::Expr>) {
        let Some(ast::Expr {
            kind: ast::ExprKind::Object(props),
            ..
        }) = init.and_then(object_literal_init)
        else {
            return;
        };
        let names: Vec<String> = props
            .iter()
            .filter(|(k, _)| k.name == "...")
            .filter_map(|(_, v)| match &v.kind {
                ast::ExprKind::Ident(id) => Some(id.name.clone()),
                _ => None,
            })
            .collect();
        if !names.is_empty() {
            self.literal_spreads.insert(span, names);
        }
    }

    /// The properties of object literal constant type `own` interface
    /// `iface` does not have, as an object type (of primitive values, the
    /// same in every check); `None` when there are none.
    fn extra_fields(&mut self, own: Ty, iface: Ty) -> Option<Ty> {
        fn simple(t: Ty) -> bool {
            t.members().iter().all(|&m| {
                matches!(m, Ty::Str | Ty::F64 | Ty::Bool)
                    || m.is_nullish()
                    || m.is_literal()
                    || m.elem().is_some_and(simple)
                    || matches!(m.kind_ref(), hir::TyKind::Object(fs) if fs.iter().all(|(_, f)| simple(*f)))
            })
        }
        let hir::TyKind::Object(fields) = own.kind() else {
            return None;
        };
        let want = self.members_of(iface)?;
        let extra: Vec<(String, Ty)> = fields
            .into_iter()
            .filter(|(n, _)| {
                // (Or an accessor, the name being one of a class's somewhere.)
                let getter = getter(n);
                !want.fields.iter().any(|f| f.0 == *n)
                    && !want.methods.iter().any(|m| m.0 == getter)
            })
            .map(|(n, t)| (n, t.widened()))
            .collect();
        (!extra.is_empty() && extra.iter().all(|(_, t)| simple(*t))).then(|| Ty::object(extra))
    }
}
