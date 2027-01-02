//! `as`, and values read by name at run time (design doc 11.17).

use super::coerce::{literal_narrowing, reads_only, same_value};
use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{getter, method_field, MemberName},
        Diagnostic, Span,
    },
    hir,
    hir::{Const, ExprKind, Place, Ty},
    types::{
        hir_build::{error_expr, mk},
        iface::conform::fn_like,
        namespace::PRELUDE_NS,
        Checker,
    },
};

impl Checker<'_> {
    /// What `make` gives for `e`, or, where `e` is a property of an object
    /// that may be any (of an open interface) and so may hold a value of
    /// another type, for the value that is there: `typeof cfg.port`,
    /// `cfg.mode === "dark"`, where JavaScript uses it as it is.
    pub(crate) fn as_it_is(
        &mut self,
        e: hir::Expr,
        make: &mut dyn FnMut(&mut Self, hir::Expr) -> hir::Expr,
    ) -> hir::Expr {
        let read = self.read_as_it_is(&e);
        let closed = make(self, e);
        let Some((iface, value)) = read else {
            return closed;
        };
        let open = make(self, value);
        Self::if_open(iface, open, closed)
    }

    /// See [`ExprKind::IfOpen`].
    pub(super) fn if_open(iface: hir::IfaceId, open: hir::Expr, closed: hir::Expr) -> hir::Expr {
        if open.ty != closed.ty {
            return closed;
        }
        let (ty, span) = (closed.ty, closed.span);
        let kind = ExprKind::IfOpen {
            iface,
            open: Box::new(open),
            closed: Box::new(closed),
        };
        mk(kind, ty, span)
    }

    /// The read of the property of an interface that `e` is, by its name,
    /// and the interface.
    pub(super) fn read_as_it_is(&mut self, e: &hir::Expr) -> Option<(hir::IfaceId, hir::Expr)> {
        /// Whether evaluating `e` again changes nothing.
        fn is_path(e: &hir::Expr) -> bool {
            match &e.kind {
                ExprKind::Load(Place::Field { object, .. } | Place::IfaceField { object, .. }) => {
                    is_path(object)
                }
                ExprKind::Load(Place::Elem { array, index }) => is_path(array) && is_path(index),
                ExprKind::Load(_) | ExprKind::Const(_) => true,
                ExprKind::Seq { stmts, value } => stmts.is_empty() && is_path(value),
                ExprKind::Deref { expr: x, .. }
                | ExprKind::NonNull(x)
                | ExprKind::UnboxValue(x)
                | ExprKind::CheckedCast(x)
                | ExprKind::Impossible(x) => is_path(x),
                _ => false,
            }
        }
        match &e.kind {
            ExprKind::Load(Place::IfaceField {
                object,
                iface,
                member,
            }) => {
                if e.ty.is_dynamic() || object.ty.tuple_array().is_some() || !is_path(object) {
                    return None;
                }
                let members = self.members_of(object.ty)?;
                let (name, ..) = members.fields.get(*member as usize)?;
                if self.accessors.is_class_method(name) {
                    return None;
                }
                let key = Self::str_const(name, e.span);
                let args = vec![(**object).clone(), key];
                Some((
                    *iface,
                    self.any_prim(hir::InstPrim::ReflectProp, args, e.span),
                ))
            }
            ExprKind::Seq { stmts, value } if stmts.is_empty() => self.read_as_it_is(value),
            ExprKind::NonNull(x) | ExprKind::UnboxValue(x) | ExprKind::CheckedCast(x) => {
                self.read_as_it_is(x)
            }
            _ => None,
        }
    }

    /// Opens (see `implicit_open`) the object types in `t`, the target of
    /// a conversion of an `any` value: in it, as array elements,
    /// dictionary values and union members, and in their properties.
    pub(super) fn open_dynamic_target(&mut self, t: Ty, seen: &mut HashSet<Ty>) {
        for m in t.flat().members() {
            if m.is_nullish() || !seen.insert(m) {
                continue;
            }
            if m.signature().is_some() {
                // (Its adapter, for functions in the value.)
                if !m.is_structural() {
                    self.any_to_callable(m);
                }
                continue;
            }
            if let Some(e) = m.elem() {
                self.open_dynamic_target(e, seen);
            } else if let Some(es) = m.tuple_fields() {
                for x in es {
                    self.open_dynamic_target(x, seen);
                }
            } else if let Some(v) = m.dict_value() {
                self.open_dynamic_target(v, seen);
            } else if !m.is_structural() {
                self.open_view_of(m);
            } else {
                if !self.opened_ifaces.contains(&m) {
                    self.opened_ifaces.push(m);
                }
                self.arrays_as(m, seen);
                let members = self.members_of(m).unwrap_or_default();
                for f in &members.fields {
                    self.open_dynamic_target(f.1, seen);
                }
                // (A `Box<number>` its method gives, or takes, as a
                // `Box<any>`: which object it is of is not known.)
                for (_, params, ret) in &members.methods {
                    self.open_view_of(*ret);
                    for &p in params {
                        self.open_viewed(p);
                    }
                }
                for g in members.methods.iter().filter(|g| g.0.is_getter()) {
                    self.open_dynamic_target(g.2, seen);
                }
            }
        }
    }

    /// An `any` for iterable type `t` may be an array, whose elements are
    /// then checked (see `hir::Iface::array`), or a string. (The prelude
    /// has looked for both before, see `__anyElems`.)
    fn arrays_as(&mut self, t: Ty, seen: &mut HashSet<Ty>) {
        let prelude = self.ns.split('.').next() == Some(PRELUDE_NS);
        let unknown = self.probing == 0 && !prelude;
        let Some(elem) = self.iterable_elem(t).filter(|_| unknown) else {
            return;
        };
        let array = Ty::array(elem);
        if elem.is_dynamic() || self.castable(array) {
            self.open_dynamic_target(elem, seen);
            self.register_cast_target(array);
            self.opened_impls.insert((array, t));
        }
        // (And one of numbers or booleans alone, which are stored so.)
        let of = |m: Ty| elem.is_dynamic() || elem.has_member(m);
        let more = [
            (Ty::Str, Ty::Str),
            (Ty::F64, Ty::array(Ty::F64)),
            (Ty::Bool, Ty::array(Ty::Bool)),
        ];
        let more = more.into_iter().filter(|m| of(m.0)).map(|m| (m.1, t));
        self.opened_impls.extend(more);
    }

    /// Opens what code that has a value of type `t` as `any` may give it:
    /// the parameters of the functions it holds: itself, a member of a union
    /// (an optional callback), and those in its properties and elements
    /// (`props.onOpen`, `props` being `any`); and its properties and the
    /// elements of the arrays it holds (`props.items.push(x)`). Properties
    /// are given values, and those of instances of classes looked into, when
    /// code reads or writes ones of the name of an `any` value (see
    /// [`AnyProperties`]).
    pub(super) fn open_called_dynamically(&mut self, t: Ty) {
        let new = !self.called_dynamically.contains(&t) || self.closures_only.contains(&t);
        if self.probing == 0 && new {
            self.open_given(vec![t], Vec::new());
        }
    }

    /// The same for the closure `func` of type `t`: other functions of that
    /// type are not called for it.
    pub(super) fn open_called_closure(&mut self, func: hir::FuncId, t: Ty) {
        if self.probing > 0 {
            return;
        }
        self.closures_as_any.insert(func);
        if !self.called_dynamically.contains(&t) {
            self.closures_only.insert(t);
            self.open_given(vec![t], Vec::new());
        }
    }

    /// Opens what code that has values of the types `todo` as `any` may give
    /// them (see `open_called_dynamically`), and what it gives as `given`.
    fn open_given(&mut self, mut todo: Vec<Ty>, mut given: Vec<Ty>) {
        let before = self.opened_ifaces.len();
        // (`arrays_as` differs in the prelude.)
        let prelude = self.ns.split('.').next() == Some(PRELUDE_NS);
        let mut seen = match prelude {
            true => HashSet::default(),
            false => std::mem::take(&mut self.given_dynamically),
        };
        while let Some(t) = todo.pop() {
            // (Of a closure's type its closures only, unless it is met again.)
            let known = !self.called_dynamically.insert(t);
            let functions = match known {
                true => self.closures_only.remove(&t),
                false => !self.closures_only.contains(&t),
            };
            if functions {
                self.note_functions_as_any(t);
            }
            if known {
                continue;
            }
            for m in t.flat().members() {
                if m.is_nullish() || m.is_dynamic() {
                    continue;
                }
                if let Some((params, ret)) = m.signature() {
                    given.extend(params);
                    // (A function it returns is called so too.)
                    todo.push(ret);
                } else if let Some(e) = m.elem() {
                    if !m.is_readonly_array() {
                        given.extend(self.any_properties.written(ELEMENTS, e));
                    }
                    todo.push(e);
                } else if let Some(v) = m.dict_value() {
                    given.extend(self.any_properties.written(VALUES, v));
                    todo.push(v);
                } else if let Some(es) = m.tuple_fields() {
                    given.extend(&es);
                    todo.extend(es);
                } else if m.is_structural() {
                    let members = self.members_of(m).unwrap_or_default();
                    for f in &members.fields {
                        given.extend(self.any_properties.written(&f.0, f.1));
                        todo.push(f.1);
                    }
                    for (_, params, r) in &members.methods {
                        todo.push(*r);
                        given.extend(params);
                    }
                } else if let Some(c) = self.class_index(m) {
                    for f in &self.classes[c].fields {
                        given.extend(self.any_properties.written(&f.name, f.ty));
                        todo.extend(self.any_properties.read(&f.name, f.ty));
                    }
                    for m in &self.classes[c].methods {
                        for &p in &self.funcs[m.func.0 as usize].params {
                            given.extend(self.any_properties.called(&m.name, p));
                        }
                    }
                    // (A function in a field may be read by a name computed.)
                    for i in 0..self.classes[c].fields.len() {
                        self.note_functions_as_any(self.classes[c].fields[i].ty);
                    }
                }
            }
        }
        for t in given {
            self.open_dynamic_target(t, &mut seen);
        }
        if !prelude {
            self.given_dynamically = seen;
        }
        // (Not looked at again: a speculation's undo keeps them.)
        let opened = self.opened_ifaces[before..].to_vec();
        self.sticky_opened.extend(opened);
    }

    /// Notes that the functions of type `t`, or of its members, are values
    /// used as `any`.
    fn note_functions_as_any(&mut self, t: Ty) {
        for m in t.flat().members() {
            if m.signature().is_some() && !self.functions_as_any.contains(&m) {
                self.functions_as_any.push(m);
            }
        }
    }

    /// Notes that code reads (or calls), or writes, property `key` of a
    /// value that is `any`. (A read by a name it computes is none of a
    /// known name: most programs have one, and all types would be opened.)
    pub(super) fn note_any_property(&mut self, key: &hir::Expr, write: bool, span: Span) {
        if self.probing > 0 {
            return;
        }
        let of_program = !self.in_prelude(span);
        let (todo, mut given) = match &key.kind {
            ExprKind::Const(Const::Str(name)) => self.any_properties.note(name, write),
            _ if !write || self.is_symbol(key.ty) => return,
            _ if key.ty.is_numeric() => (Vec::new(), Vec::new()),
            _ if !of_program => return,
            _ => (Vec::new(), self.any_properties.written.note_all()),
        };
        if of_program && write {
            for of in [ELEMENTS, VALUES] {
                given.extend(self.any_properties.written.note(of));
            }
        }
        // (The prelude gives the methods it calls no objects of its own.)
        if let (true, false, ExprKind::Const(Const::Str(name))) = (of_program, write, &key.kind) {
            given.extend(self.any_properties.called.note(name));
        }
        if !(todo.is_empty() && given.is_empty()) {
            self.open_given(todo, given);
        }
    }

    /// Notes that the program calls methods of `any` values by names it
    /// computes.
    pub(super) fn note_called_by_key(&mut self) {
        self.any_called_by_key = true;
        if self.probing == 0 {
            let given = self.any_properties.called.note_all();
            self.open_given(Vec::new(), given);
        }
    }

    /// Notes that code writes elements of `array`, or values of a dictionary
    /// with any keys, of type `value`: when that is dynamic, it may be of
    /// another type that was used as `any`.
    pub(crate) fn note_values_written(&mut self, array: &hir::Expr, value: Ty, span: Span) {
        if !value.is_dynamic() || self.probing > 0 {
            return;
        }
        // (The prelude's functions write to arrays they make, but for the
        // methods of arrays that change them: `unshift`.)
        let is_this = matches!(array.kind, ExprKind::Load(Place::Local(hir::LocalId(0))));
        if self.in_prelude(span) && !is_this {
            return;
        }
        let of = match array.ty.dict_value() {
            Some(_) => VALUES,
            None => ELEMENTS,
        };
        let given = self.any_properties.written.note(of);
        if !given.is_empty() {
            self.open_given(Vec::new(), given);
        }
    }

    /// Opens what the arguments of function type `target` (or of one of its
    /// members) hold, where function `from`, used as such, takes `any`
    /// (`(props: any) => E` as `(props: Props) => E`).
    pub(super) fn open_passed_dynamically(&mut self, from: Ty, target: Ty) {
        let Some((takes, _)) = from.signature() else {
            return;
        };
        if !takes.iter().any(|t| t.is_dynamic()) {
            return;
        }
        for m in target.members() {
            let Some((given, _)) = m.signature() else {
                continue;
            };
            for (t, &g) in takes.iter().zip(given) {
                if t.is_dynamic() && !g.is_dynamic() {
                    self.open_called_dynamically(g);
                }
            }
        }
    }

    /// Has the properties of values of the object types `types` read by name.
    pub(crate) fn open_ifaces_of(&mut self, types: &[Ty]) {
        for t in types {
            if !self.opened_ifaces.contains(t) {
                self.opened_ifaces.push(*t);
            }
        }
    }

    /// `x as T` emits no instructions (design doc 11.14): it is accepted only
    /// when the implicit conversion to `T` keeps the value as it is
    /// (identity, a literal to its base, a class upcast, an object to an
    /// interface, a reference into a union of references). Downcasts are
    /// written as narrowing; conversions as calls (`i32(x)`).
    pub(crate) fn as_cast(&mut self, x: hir::Expr, target: Ty, span: Span) -> hir::Expr {
        if x.ty == Ty::Error || target == Ty::Error {
            return error_expr(span);
        }
        // `x as never` stands where any type is wanted: an `any`.
        let target = if target == Ty::Never { Ty::Any } else { target };
        if x.ty == target {
            return x;
        }
        let from = x.ty;
        // (No value, nor an object with a property of type `never`: in code
        // of a generic function not reached for this instance.)
        let none = match from.kind() {
            hir::TyKind::Object(fields, _) => fields.iter().any(|f| f.1 == Ty::Never),
            _ => from == Ty::Never,
        };
        if none {
            return self.coerce(hir::Expr { ty: Ty::Never, ..x }, target);
        }
        // To literal types of the value's (`m[2] as "class" | "interface"`,
        // `Object.keys(o) as K[]`): the same representation, the values
        // are not checked (as in TypeScript).
        if literal_narrowing(from, target) {
            let mut x = x;
            x.ty = target;
            return x;
        }
        if from.is_dynamic() && !target.is_dynamic() {
            if let Some(func) = self.any_to_promise_or(target) {
                let args = vec![hir::Expr { ty: Ty::Any, ..x }];
                return mk(ExprKind::Call { func, args }, target, span);
            }
        }
        let mark = self.diags.len();
        let y = self.coerce(x.clone(), target);
        let converted = self.has_errors_since(mark);
        self.diags.truncate(mark);
        // (A primitive as `any`, `unknown` or a union with its type is boxed:
        // the same value.)
        let widened = from
            .members()
            .iter()
            .all(|m| (target.members().iter()).any(|t| m == t || m.lit_within(*t)));
        let base = self.extends_class(from.non_null(), target.non_null());
        if !converted && (same_value(&x, &y) || target.is_dynamic() || widened || base) {
            return y;
        }
        let x = match self.cast_view(x, target) {
            Ok(view) => return view,
            Err(x) => x,
        };
        // A class instance as an object type with optional properties the
        // class does not declare (`err as { code?: string }`): they are
        // read from the object's dynamic area (design doc 11.17).
        if let Some(missing) = self.open_conversion(from, target) {
            let mut list = missing
                .iter()
                .take(4)
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ");
            if missing.len() > 4 {
                list.push_str(&format!(" and {} more", missing.len() - 4));
            }
            if from.class().is_some() {
                self.perf(
                    codes::PERF_DYN_PROP,
                    format!(
                        "`{from}` does not declare {list} of `{target}`; read by name from the object at run time"
                    ),
                    span,
                    "declare the properties in the class, or narrow to a class that has them",
                );
            } else {
                self.perf(
                    codes::PERF_OPEN_IFACE,
                    format!(
                        "an object without {list} used as `{target}`: its properties are read by name at run time"
                    ),
                    span,
                    "build the object with all of its properties",
                );
            }
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // A downcast (`height as number` for `number | string | undefined`,
        // `data as string` for `unknown`, `animal as Dog`): checked at run
        // time, a `TypeError` when the value is not of the type (TypeScript
        // does not check).
        let downcast = from.is_dynamic()
            || target.members().iter().all(|&t| {
                from.members().iter().any(|&m| {
                    t == m
                        || t.lit_within(m)
                        || self.same_repr_subtype(t, m)
                        || self.upcasts_to(t, m)
                        // (A class of the interface's, `animal as Dog`.)
                        || m.is_structural()
                            && self.class_index(t).is_some()
                            && self.can_coerce_to(t, m)
                        // (An interface extending the class, `e as MsgEvent`.)
                        || self.extends_class(t, m)
                })
            });
        if downcast && !target.is_dynamic() {
            let (y, d) = self.speculate(|c| c.narrow_checked(x.clone(), target));
            let checked = |e: &hir::Expr| match &e.kind {
                ExprKind::CheckedCast(_) | ExprKind::NonNull(_) => true,
                ExprKind::UnboxValue(inner) => matches!(inner.kind, ExprKind::NonNull(_)),
                _ => false,
            };
            if !d.has_errors() && y.ty == target && checked(&y) {
                // (A JSON object in an `unknown` reads by name, as in an
                // `any`.)
                if from.is_dynamic() {
                    self.open_dynamic_target(target, &mut HashSet::default());
                }
                return y;
            }
        }
        if from.is_reference() && matches!(target, Ty::AnyObject | Ty::AnyFunction) {
            return mk(ExprKind::CheckedCast(Box::new(x)), target, span);
        }
        if let Some(w) = self.fn_downcast(&x, target, span) {
            return w;
        }
        // `unknown` or `any` as a function type (`ctx.get(key) as () => T`):
        // as `any` is converted, through an adapter checking what it
        // returns (a value of `unknown` is one of `any`). So does one of
        // several function types, called as it was made when it is of it.
        let is_function = |t: &Ty| t.signature().is_some();
        // (And one of a union with the function type among others, `string |
        // (() => T)`.)
        let has_it = from.is_union() && (target.members().iter()).all(|&m| from.has_member(m));
        let functions = has_it || (from.members().iter()).all(|m| m.is_nullish() || is_function(m));
        if (from.is_dynamic() || functions) && target.members().iter().any(is_function) {
            let mut a = x.clone();
            a.ty = Ty::Any;
            let (y, d) = self.speculate(|c| c.coerce(a, target));
            if !d.has_errors() && y.ty == target {
                self.open_called_dynamically(from);
                return y;
            }
        }
        // An object type as one with properties of narrower types (`items as
        // Item<"bold" | "italic">[]` for `Item<"bold" | "italic" | "link">[]`):
        // the target read by name, its properties checked when read.
        if self.struct_narrowing(from, target).is_some() {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!(
                    "`{from}` used as `{target}`: its properties are read by name at run time, checked when read"
                ),
                span,
                "build the objects with the narrower types",
            );
            return self.narrow_struct(x, target).expect("a narrower type");
        }
        // A union of object types as an object type some of its members
        // convert to (`row as { title: string }` for `{ week: number } |
        // { title: string; detail: string }`, as TypeScript allows): the
        // target read by name, its properties checked when read
        // (`undefined` for a member without them).
        if self.union_open(from, target) {
            self.perf(
                codes::PERF_OPEN_IFACE,
                format!("`{from}` used as `{target}`: its properties are read by name at run time"),
                span,
                "narrow the value first (`in`, a discriminant)",
            );
            if !self.opened_ifaces.contains(&target) {
                self.opened_ifaces.push(target);
            }
            let mut x = x;
            x.ty = target;
            return x;
        }
        // An array or a tuple as one of elements that are some of its own
        // (`pairs as [string, string][]` of `[string, string | File][]`):
        // the same one, its elements checked.
        if self.elements_narrow(from, target) {
            let any = self.coerce(x, Ty::Any);
            return self.cast_dynamic(any, target);
        }
        let mut diag = Diagnostic::error(
            codes::TYPE_MISMATCH,
            format!("cannot convert `{from}` to `{target}` with `as`"),
        )
        .with_span(span)
        .with_note("`as` never converts the value: it changes the static type, or narrows to a type checked at run time (a union member, a subclass)");
        if !converted {
            diag = diag.with_help(format!(
                "the conversion changes the value's representation; write it out instead of `as` (e.g. `{target}(x)` for numbers), or assign to a `{target}` variable"
            ));
        } else if from.is_numeric() && target.is_numeric() {
            diag = diag.with_help(format!("convert numbers explicitly, e.g. `{target}(x)`"));
        } else if from.is_dynamic() || self.may_overlap(from, target.non_null()) {
            diag = diag.with_help("narrow the value instead, e.g. with `instanceof` or `typeof`");
        }
        self.diags.push(diag);
        error_expr(span)
    }

    /// The types of the elements of an array or a tuple (which may be `null`
    /// or `undefined`).
    pub(super) fn elements(&self, t: Ty) -> Option<Vec<Ty>> {
        let t = t.non_null();
        t.tuple_fields().or_else(|| t.elem().map(|e| vec![e]))
    }

    /// Whether `from` and `target` are arrays or tuples (or may be `null` or
    /// `undefined`) and values of elements of the one may be of those of the
    /// other, checked at run time.
    fn elements_narrow(&self, from: Ty, target: Ty) -> bool {
        let (f, t) = (from.non_null(), target.non_null());
        let (Some(have), Some(want)) = (self.elements(f), self.elements(t)) else {
            return false;
        };
        if from.is_readonly_array() && !target.is_readonly_array() || !self.castable(target) {
            return false;
        }
        if f.elem().is_none() && t.elem().is_none() && have.len() != want.len() {
            return false;
        }
        let overlap = |f: Ty, t: Ty| {
            f.is_dynamic()
                || (t.members().iter()).any(|t| {
                    let of = |f: &Ty| f == t || t.lit_within(*f) || f.lit_within(*t);
                    f.members().iter().any(of)
                })
                || self.elements_narrow(f, t)
        };
        let n = have.len().max(want.len());
        (0..n).all(|i| overlap(have[i % have.len()], want[i % want.len()]))
    }

    /// `x`, of an object type, as object type `target` of narrower
    /// properties and results of methods, checked when read and called.
    pub(crate) fn narrow_struct(&mut self, x: hir::Expr, target: Ty) -> Option<hir::Expr> {
        let opened = self.struct_narrowing(x.ty, target)?;
        self.open_ifaces_of(&opened);
        Some(hir::Expr { ty: target, ..x })
    }

    /// Object type (or array of such, or with `null` / `undefined`)
    /// `target` when it has properties of object type `from` with narrower
    /// types (of their values, checked when read; object types and arrays
    /// of them likewise) or methods with narrower results (likewise), or
    /// optional ones `from` lacks (`undefined`); the object types read by name.
    /// (`from` may have other properties.)
    fn struct_narrowing(&mut self, from: Ty, target: Ty) -> Option<Vec<Ty>> {
        let mut out = Vec::new();
        self.struct_narrowing_in(from, target, &mut out, &mut Vec::new())?;
        (!out.is_empty()).then_some(out)
    }

    fn struct_narrowing_in(
        &mut self,
        from: Ty,
        target: Ty,
        out: &mut Vec<Ty>,
        seen: &mut Vec<(Ty, Ty)>,
    ) -> Option<()> {
        if from == target {
            return Some(());
        }
        // (`null` / `undefined` pass through.)
        let (f, t) = (from.non_null(), target.non_null());
        if (f != from || t != target) && f != Ty::Never && t != Ty::Never {
            return self.struct_narrowing_in(f, t, out, seen);
        }
        if let (Some(f), Some(t)) = (from.elem(), target.elem()) {
            if from.is_readonly_array() && !target.is_readonly_array() {
                return None;
            }
            return self.struct_narrowing_in(f, t, out, seen);
        }
        // (A dictionary of any values, `Record<string, unknown>`: the
        // properties are looked for when used.)
        let open = |v: Ty| v.is_dynamic() || v.is_union();
        if from.dict_value().is_some_and(open) && target.is_structural() {
            let want = self.members_of(target)?;
            let read = want.fields.iter().all(|f| self.castable(f.1));
            if !read || !want.methods.is_empty() || want.ctor.is_some() || !want.generic.is_empty()
            {
                return None;
            }
            if !out.contains(&target) {
                out.push(target);
            }
            return Some(());
        }
        if from.is_union() || target.is_union() || !from.is_structural() || !target.is_structural()
        {
            return None;
        }
        if from.elem().is_some()
            || target.elem().is_some()
            || from.tuple_array().is_some()
            || target.tuple_array().is_some()
        {
            return None;
        }
        if seen.contains(&(from, target)) {
            return Some(());
        }
        let have = self.members_of(from)?;
        let want = self.members_of(target)?;
        if want.ctor.is_some() || !want.generic.is_empty() {
            return None;
        }
        // (An interface extending `from`, `animal as Dog`: the members it
        // adds are looked for when used.)
        let extends = self.can_coerce_to(target, from);
        // (Properties, and accessors: the names of a class's somewhere.)
        let mut pairs = Vec::new();
        let mut results = Vec::new();
        for (n, u, _) in &want.fields {
            match have.property(n) {
                Some(t) => pairs.push((*u, t)),
                // (Lacking an optional one: read as `undefined`.)
                None if extends && self.read_by_adapter(*u) => {}
                None if (extends || u.has_member(Ty::Undefined)) && self.castable(*u) => {}
                None => return None,
            }
        }
        for (n, ps, r) in &want.methods {
            let Some(m) = have.methods.iter().find(|m| m.0 == *n) else {
                // (A property of the one, an accessor of the other.)
                let field = n.accessor_of().and_then(|p| have.property(p));
                if let Some(t) = field {
                    if n.is_getter() {
                        pairs.push((*r, t));
                    }
                    continue;
                }
                if extends {
                    continue;
                }
                return None;
            };
            if n.is_getter() && ps.is_empty() && m.1.is_empty() {
                pairs.push((*r, m.2));
            } else if n.is_setter() {
                if ps.len() != 1 || m.1.len() != 1 || *r != m.2 {
                    return None;
                }
            } else {
                // (Arguments are passed on as to a method that fits.)
                let wider = |c: &mut Self, (p, q): (&Ty, &Ty)| {
                    p == q || c.can_coerce_to(*p, *q) || c.can_coerce_to(*q, *p)
                };
                if m.1.len() > ps.len() || !ps.iter().zip(&m.1).all(|p| wider(self, p)) {
                    return None;
                }
                if *r != m.2 && !self.can_coerce_to(m.2, *r) {
                    results.push(*r);
                    pairs.push((*r, m.2));
                }
            }
        }
        seen.push((from, target));
        let mut fn_results = Vec::new();
        let fits = pairs.into_iter().all(|(u, t)| {
            if u == t {
                return true;
            }
            // (Functions with narrower results.)
            if fn_like(t) && fn_like(u) {
                fn_results.push(u);
                return self.can_coerce_to(t, u) || self.result_narrows(t, u);
            }
            // (A narrower union: `string | undefined` of `string | null |
            // undefined`.)
            let within = u.members().iter().all(|m| {
                t.members()
                    .iter()
                    .any(|n| m == n || m.lit_within(*n) || literal_narrowing(*n, *m))
            });
            if (within || u.lit_within(t) || literal_narrowing(t, u)) && self.castable(u) {
                return true;
            }
            self.struct_narrowing_in(t, u, out, seen).is_some()
        });
        seen.pop();
        if !fits {
            return None;
        }
        if !out.contains(&target) {
            out.push(target);
        }
        // (Checked where the methods are called.)
        results.extend(fn_results);
        if !results.is_empty() {
            for r in results {
                self.register_cast_target(r);
            }
            self.narrowed_ifaces.insert(target);
        }
        Some(())
    }

    /// A value of object type `from` used where object type or interface
    /// `target` is expected, `target` having optional properties `from`
    /// lacks (`{ stiffness: number }` for `{ stiffness?: number; mass?:
    /// number }`, as TypeScript allows): the value as it is, the missing
    /// properties read by name at run time (P2005, design doc 11.17).
    /// Properties holding such objects are checked the same way. `None`
    /// (and nothing reported) when it does not fit.
    pub(crate) fn implicit_open(
        &mut self,
        e: hir::Expr,
        target: Ty,
    ) -> Result<hir::Expr, hir::Expr> {
        crate::types::prof("implicit_open", || self.implicit_open_(e, target))
    }

    fn implicit_open_(&mut self, e: hir::Expr, target: Ty) -> Result<hir::Expr, hir::Expr> {
        if self.no_implicit_open {
            return Err(e);
        }
        let mut missing = Vec::new();
        let mut opened = Vec::new();
        if !self.open_fit(e.ty, target, &mut missing, &mut opened, 0) || opened.is_empty() {
            return Err(e);
        }
        let mut list = missing
            .iter()
            .take(4)
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if missing.len() > 4 {
            list.push_str(&format!(" and {} more", missing.len() - 4));
        }
        let what = if missing.is_empty() {
            format!("an object of type `{}`", e.ty)
        } else {
            format!("an object without {list}")
        };
        self.perf(
            codes::PERF_OPEN_IFACE,
            format!("{what} used as `{target}`: its properties are read by name at run time"),
            e.span,
            "build the object with all of its properties",
        );
        self.open_ifaces_of(&opened);
        let mut e = e;
        e.ty = target;
        Ok(e)
    }

    /// Whether a value of type `from` can be used as `target` as it is,
    /// reading properties of object types it lacks by name (see
    /// `implicit_open`): those properties go to `missing`, the target
    /// types read that way to `opened`.
    pub(super) fn open_fit(
        &mut self,
        from: Ty,
        target: Ty,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        if from == target || self.same_repr_subtype(from, target) {
            return true;
        }
        if depth > 16 {
            return false;
        }
        // (A union with a recursive alias among its members, `Item | null`
        // in `Item`'s definition: as the union of their members.)
        let (ff, tf) = (from.flat(), target.flat());
        if ff != from || tf != target {
            return self.open_fit(ff, tf, missing, opened, depth);
        }
        // `S | undefined` for `T | null | undefined`: `S` for `T`.
        if from.is_nullable() && target.is_nullable() && depth > 0 {
            let covered = from
                .members()
                .iter()
                .filter(|m| m.is_nullish())
                .all(|m| target.members().contains(m));
            if covered && from.non_null() != from {
                return self.open_fit(from.non_null(), target, missing, opened, depth);
            }
        }
        // A property of an object type for a dictionary (`nodes: { a:
        // string }` for `nodes?: Record<string, string> | null`): read by
        // name, so copied into a dictionary when read.
        if depth > 0 && matches!(from.kind(), hir::TyKind::Object(..)) {
            if let Some(v) = Self::dict_member(target).and_then(|d| d.dict_value()) {
                if self.dict_view(from, Ty::dict(v)) {
                    return true;
                }
                let methods = self.members_of(from).map(|m| m.methods.clone());
                // (Accessor pairs too: a name used for an accessor anywhere is
                // one on every object type.)
                return methods.is_some_and(|ms| ms.iter().all(|m| m.0.is_accessor()))
                    && self
                        .fields_of(from)
                        .is_some_and(|fs| fs.iter().all(|(_, t)| self.can_coerce_to(*t, v)));
            }
        }
        // Arrays of such objects (`J[]` for `DocNode[]`), their elements
        // read as the target's (written ones checked, as for any array
        // used as one of a supertype's); a `readonly` one passed as such.
        // (A tuple of them too, and of `string | T[]` the array type.)
        if depth > 0 || reads_only(target) {
            let from_arr = from.tuple_array().unwrap_or(from);
            let tn = target.non_null();
            let tarr = match tn
                .members()
                .into_iter()
                .filter(|m| m.elem().is_some())
                .collect::<Vec<_>>()[..]
            {
                [t] if tn.is_union() && from_arr.elem().is_some() => t,
                _ => tn,
            };
            if let (Some(a), Some(b)) = (from_arr.elem(), tarr.elem()) {
                if tarr.is_union() {
                    return false;
                }
                let same_kind = !from_arr.is_readonly_array() || tarr.is_readonly_array();
                return same_kind
                    && a.members().iter().all(|m| m.is_structural())
                    && self.open_fit(a, b, missing, opened, depth + 1);
            }
        }
        // A function of another signature (fewer parameters, a wider
        // result, as TypeScript allows): read by name, so adapted when read.
        if depth > 0 && self.fn_field_converts(from, target) {
            return true;
        }
        // A property's value of another type (`number` for `number |
        // string`): read by name, so converted when read.
        if depth > 0
            && from != Ty::AnyObject
            && from.dict_value().is_none()
            && from.members().iter().all(|m| !m.is_structural())
        {
            return self.can_coerce_to(from, target);
        }
        // (For a union: each member a member of it, or fitting its one
        // object type, `false | { borderWidth: number }` for `ViewStyle |
        // false | null`.)
        // (Or, for a union of object types, `{ translateX: AV } | { rotate:
        // AV }` for `{ translateX: number | AN } | { rotate: ... } | ...`,
        // the one of them it fits.)
        if from.is_union() && target.is_union() {
            let to = target.members();
            return from.members().into_iter().all(|m| {
                if to.contains(&m) || to.iter().any(|t| m.lit_within(*t)) {
                    return true;
                }
                if m.is_nullish() {
                    return false;
                }
                if target.is_nullable() {
                    return self.open_fit(m, target, missing, opened, depth + 1);
                }
                self.open_fit_one(m, &to, missing, opened, depth + 1)
            });
        }
        if from.is_structural() && !target.is_nullable() && target.is_union() {
            let to = target.members();
            if to.iter().all(|t| t.is_structural() && t.elem().is_none()) {
                return self.open_fit_one(from, &to, missing, opened, depth + 1);
            }
        }
        // `S | undefined` (an optional property) holding an `S`.
        if target.is_nullable() && !from.is_nullable() {
            let mut rest: Vec<Ty> = target
                .members()
                .into_iter()
                .filter(|m| !m.is_nullish())
                .collect();
            // (Of `StyleProp<TextStyle>`, `TextStyle | false |
            // RecursiveArray<…>`, the object type, for an object.)
            // (An `object`: the one object type it fits.)
            if rest.len() > 1 && (from == Ty::AnyObject || from.dict_value().is_some()) {
                return self.open_fit_one(from, &rest, missing, opened, depth + 1);
            }
            if rest.len() > 1 && from.is_structural() && from.elem().is_none() {
                rest.retain(|m| {
                    m.is_structural() && m.elem().is_none() && m.tuple_array().is_none()
                });
            }
            // (Of several object types, the one it fits: `{ label }` for
            // `{ type: "separator" } | { label?; … } | null`.)
            return match rest[..] {
                [t] => self.open_fit(from, t, missing, opened, depth + 1),
                [_, _, ..] if from.is_structural() && from.elem().is_none() => {
                    self.open_fit_one(from, &rest, missing, opened, depth + 1)
                }
                _ => false,
            };
        }
        // A union of such values: each member fits.
        if from.is_union() && !target.is_union() {
            return from
                .members()
                .into_iter()
                .all(|m| !m.is_nullish() && self.open_fit(m, target, missing, opened, depth + 1));
        }
        // An `object` for an object type whose properties are all optional
        // (`() => object` for `() => InputStyle`, as TypeScript allows): all
        // of them read by name.
        // (A dictionary too, `{ position: "absolute", ...style }` with
        // `style: Record<string, number>` for `ViewStyle`: as TypeScript,
        // which does not hold its values against optional properties, its
        // entries checked when read.)
        if (from.dict_value().is_some() || from == Ty::AnyObject)
            && target.is_structural()
            && target.elem().is_none()
        {
            let want = self.members_of(target).and_then(|m| m.only_properties());
            let Some(want) = want.filter(|w| !w.is_empty()) else {
                return false;
            };
            let optional = |t: Ty| t.has_member(Ty::Undefined) && self.castable(t);
            if !want.iter().all(|p| optional(p.1)) {
                return false;
            }
            missing.extend(want.into_iter().map(|p| p.0));
            if !opened.contains(&target) {
                opened.push(target);
            }
            return true;
        }
        // An instance given more properties (`Object.assign(new TypeError(m),
        // { path })`): those are read by name.
        if let Some((_, more)) = from.ext_parts() {
            let lacks = self.open_conversion(from, target).unwrap_or_default();
            let given = |n: &String| more.iter().any(|m| m.0 == *n);
            if !lacks.iter().any(given) {
                return false;
            }
            missing.extend(lacks);
            opened.push(target);
            return true;
        }
        // (An interface value too: its object, whatever its class, read by
        // name where the target's itable is missing.)
        // (Or an object literal's class, one with accessors.)
        let anonymous = self
            .class_index(from)
            .is_some_and(|c| self.classes[c].anonymous);
        if !(from.is_structural() || anonymous) || !target.is_structural() {
            return false;
        }
        if self.structural_mismatch(from, target) == Some(None) {
            return true;
        }
        // (One of the two is an array.)
        if from.is_tuple()
            && target.is_tuple()
            && from.tuple_array().is_some() != target.tuple_array().is_some()
        {
            return false;
        }
        // (Recursive types, `content?: J[]` for `content?: DocNode[]`: fits
        // when the rest does.)
        if self.open_fit_assumed.contains(&(from, target)) {
            return true;
        }
        self.open_fit_assumed.push((from, target));
        let fits = self.open_fit_members(from, target, anonymous, missing, opened, depth);
        self.open_fit_assumed.pop();
        fits
    }

    /// Whether `from` fits exactly one of the object types `to` (see
    /// `open_fit`).
    fn open_fit_one(
        &mut self,
        from: Ty,
        to: &[Ty],
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let mut found = None;
        for &t in to
            .iter()
            .filter(|t| t.is_structural() && t.elem().is_none())
        {
            let (mut mi, mut op) = (missing.clone(), opened.clone());
            if self.open_fit(from, t, &mut mi, &mut op, depth) {
                if found.is_some() {
                    return false;
                }
                found = Some((mi, op));
            }
        }
        match found {
            Some((mi, op)) => {
                *missing = mi;
                *opened = op;
                true
            }
            None => false,
        }
    }

    /// [`Self::open_fit`] of object types `from` and `target`, by their
    /// members.
    fn open_fit_members(
        &mut self,
        from: Ty,
        target: Ty,
        anonymous: bool,
        missing: &mut Vec<String>,
        opened: &mut Vec<Ty>,
        depth: u32,
    ) -> bool {
        let have = match self.members_of(from) {
            Some(m) => Some(m),
            None if anonymous => self.class_members(from).map(std::rc::Rc::new),
            None => None,
        };
        let (Some(have), Some(want)) = (have, self.members_of(target)) else {
            return false;
        };
        if want.ctor.is_some() || !want.generic.is_empty() {
            return false;
        }
        let mut lacks = Vec::new();
        for (n, u, _) in &want.fields {
            let g = getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == *n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2))
                // (An object literal's getter: the function in its hidden
                // field `get#n#fn`.)
                .or_else(|| {
                    let lit = method_field(&g);
                    have.fields
                        .iter()
                        .find(|f| f.0 == lit)
                        .and_then(|f| f.1.signature())
                        .filter(|(ps, _)| ps.is_empty())
                        .map(|(_, r)| r)
                });
            match have_ty {
                Some(t) => {
                    if !self.open_fit(t, *u, missing, opened, depth + 1) {
                        return false;
                    }
                }
                // (`unknown` / `any` hold `undefined` too: `dragValue?:
                // unknown`.)
                None if u.has_member(Ty::Undefined) || matches!(*u, Ty::Unknown | Ty::Any) => {
                    lacks.push(n.clone())
                }
                None => return false,
            }
        }
        for (n, params, ret) in &want.methods {
            if have
                .methods
                .iter()
                .any(|m| m.0 == *n && m.1 == *params && m.2 == *ret)
            {
                continue;
            }
            let Some(prop) = n.accessor_of() else {
                return false;
            };
            let is_getter = n.is_getter();
            let want_ty = if is_getter {
                *ret
            } else {
                match params.first() {
                    Some(&p) => p,
                    None => return false,
                }
            };
            // A property `from` has (as a field or an accessor): its value
            // fits (written values are checked when written).
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == prop)
                .map(|f| f.1)
                .or_else(|| {
                    let g = getter(prop);
                    have.methods.iter().find(|m| m.0 == g).map(|m| m.2)
                });
            if let Some(t) = have_ty {
                if is_getter && !self.open_fit(t, want_ty, missing, opened, depth + 1) {
                    return false;
                }
                continue;
            }
            if !want_ty.has_member(Ty::Undefined) {
                return false;
            }
            if !lacks.iter().any(|l| l == prop) {
                lacks.push(prop.to_string());
            }
        }
        // (Without an itable for `target`, all of its properties are read
        // by name: values of types that can be checked, or functions that
        // `from` holds in fields of fitting types or lacks; see
        // `hir::Iface::field_classes`.)
        // (A property of an object type is a field of its objects' class;
        // a class's own accessor, or an object literal's getter, is not.)
        let from_class = self
            .class_index(from)
            .filter(|&c| !self.classes[c].anonymous);
        let fn_ok = |c: &Self, n: &str, u: Ty| {
            let g = getter(n);
            let accessor = from_class.is_some_and(|k| c.has_accessor(k, n))
                || have.fields.iter().any(|f| f.0 == method_field(&g));
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            fn_like(u) && !accessor && have_ty.is_none_or(|t| c.fn_field_fits(t, u))
        };
        // (A function of another signature, `fn_field_converts`: its class
        // is not among those holding the property's type, so it is read by
        // name and adapted, `hir::Iface::field_adapters`.)
        let fn_converts = |c: &mut Self, n: &str, u: Ty| {
            let g = getter(n);
            let have_ty = have
                .fields
                .iter()
                .find(|f| f.0 == n)
                .map(|f| f.1)
                .or_else(|| have.methods.iter().find(|m| m.0 == g).map(|m| m.2));
            have_ty.is_some_and(|t| c.fn_field_converts(t, u))
        };
        // (A property `from` lacks reads as `undefined` whatever its type:
        // a value of a type that cannot be checked found there at run time
        // is an error. One that is a function or another value, `boolean |
        // (() => boolean)`, is adapted whatever `from` holds.)
        let lacked = |n: &str| lacks.iter().any(|l| l == n);
        // (`unknown`, beside one that `from` lacks: any value.)
        let dynamic = |u: Ty| !lacks.is_empty() && u.is_dynamic();
        let readable = want.fields.iter().all(|f| {
            self.castable(f.1)
                || dynamic(f.1)
                || fn_ok(self, &f.0, f.1)
                || lacked(&f.0)
                || self.value_or_fn(f.1)
                || fn_converts(self, &f.0, f.1)
        }) && want.methods.iter().all(|m| match m.0.getter_of() {
            Some(p) => {
                self.castable(m.2)
                    || dynamic(m.2)
                    || fn_ok(self, p, m.2)
                    || lacked(p)
                    || self.value_or_fn(m.2)
                    || fn_converts(self, p, m.2)
            }
            None => true,
        });
        if !readable {
            return false;
        }
        missing.extend(lacks);
        if !opened.contains(&target) {
            opened.push(target);
        }
        true
    }

    /// Whether `from as target` reads `target` by name: `from` a union of
    /// object types (no `null` / `undefined`), some member converting to
    /// the object type `target`, whose properties can be checked when read.
    fn union_open(&mut self, from: Ty, target: Ty) -> bool {
        if !from.is_union() || from.is_nullable() || !target.is_structural() {
            return false;
        }
        let members = from.members();
        if !members
            .iter()
            .all(|m| m.is_structural() || self.class_index(*m).is_some())
        {
            return false;
        }
        let Some(want) = self.members_of(target) else {
            return false;
        };
        let readable = want.fields.iter().all(|f| self.castable(f.1))
            && want
                .methods
                .iter()
                .all(|m| m.0.is_setter() || (m.0.is_getter() && self.castable(m.2)));
        readable && members.iter().any(|m| self.can_coerce_to(*m, target))
    }

    /// The optional properties of object type `target` that class type
    /// `from` does not declare, when it matches `target` otherwise (as in
    /// TypeScript, where such a class is assignable to `target`); `None`
    /// when it does not match or declares them all.
    fn open_conversion(&mut self, from: Ty, target: Ty) -> Option<Vec<String>> {
        // An object type whose properties the target has (`{} as T`): the
        // target's other properties, required ones included.
        if matches!(from.kind(), crate::hir::TyKind::Object(..)) && target.is_structural() {
            let have = self.members_of(from)?;
            let want = self.members_of(target)?;
            let fits = have.only_properties()?.iter().all(|(n, t)| {
                want.property(n)
                    .is_some_and(|u| u == *t || self.same_repr_subtype(u, *t))
            });
            if !fits {
                return None;
            }
            let missing: Vec<String> = want
                .fields
                .iter()
                .map(|f| &*f.0)
                .chain(
                    (want.methods.iter())
                        .filter(|m| !m.0.is_setter())
                        .map(|m| m.0.getter_of().unwrap_or(&m.0)),
                )
                .filter(|n| have.property(n).is_none())
                .map(str::to_string)
                .collect();
            return (!missing.is_empty()).then_some(missing);
        }
        // A dictionary as an object type of properties of its values' type
        // (`Object.fromEntries(..) as Record<Id, string>`): every property
        // is read by name, from the dictionary.
        if let Some(v) = from.dict_value() {
            if !target.is_structural() {
                return None;
            }
            let want = self.members_of(target)?.only_properties()?;
            if want.is_empty() {
                return None;
            }
            let fits = want
                .iter()
                .all(|&(_, u)| u == v || self.same_repr_subtype(v, u) || self.can_coerce_to(v, u));
            return fits.then(|| want.into_iter().map(|p| p.0).collect());
        }
        let class = self.class_index(from)?;
        if !target.is_structural() || self.classes[class].is_abstract {
            return None;
        }
        let mut rest = (*self.members_of(target)?).clone();
        let mut missing = Vec::new();
        // What a `catch` caught (an `Error`; TypeScript's `unknown`): also
        // properties the target requires (`e as { code: string }`),
        // checked when read.
        // So is an object as an interface that extends its class.
        let caught = self.error_class() == Some(class) || self.extends_class(target, from);
        // (And those an instance was given.)
        let more = from.ext_parts().map(|p| p.1).unwrap_or_default();
        let declares = |c: &Self, n: &str| {
            c.classes[class].field(n).is_some()
                || c.classes[class].method(n).is_some()
                || c.classes[class].getter(n).is_some()
        };
        rest.fields.retain(|(n, t, _)| {
            let optional = t.has_member(Ty::Undefined)
                || matches!(*t, Ty::Unknown | Ty::Any)
                || (caught && self.castable(*t))
                || (more.iter()).any(|(m, u)| m == n && self.same_repr_subtype(*u, *t));
            if declares(self, n) || !optional {
                return true;
            }
            missing.push(n.clone());
            false
        });
        rest.methods.retain(|(n, _, r)| {
            let Some(prop) = n.accessor_of() else {
                return true;
            };
            if declares(self, prop) || !r.has_member(Ty::Undefined) {
                return true;
            }
            if n.is_getter() && r.non_null().signature().is_none() {
                missing.push(prop.to_string());
                return false;
            }
            true
        });
        if missing.is_empty() || self.class_mismatch(class, &rest).is_some() {
            return None;
        }
        Some(missing)
    }

    /// Whether `target` is an interface that extends the class `class` (or one
    /// that extends it).
    pub(crate) fn extends_class(&self, target: Ty, class: Ty) -> bool {
        let base = (self.iface_index(target)).and_then(|i| self.ifaces[i].class_base);
        base.zip(self.class_index(class))
            .is_some_and(|(base, c)| self.is_subclass(base, c))
    }

    /// Whether a value of type `src` may also be a `target` (a checked
    /// `as` can succeed): a union with such a member, a class and one of
    /// its subclasses, or an interface or object type and a class or
    /// another such type.
    fn may_overlap(&self, src: Ty, target: Ty) -> bool {
        if src.is_union() {
            return src
                .members()
                .iter()
                .any(|m| *m == target || self.may_overlap(*m, target));
        }
        match (self.class_index(src), self.class_index(target)) {
            (Some(a), Some(b)) => self.is_subclass(b, a),
            (_, b) if src.is_structural() => b.is_some() || target.is_structural(),
            _ => false,
        }
    }

    /// Whether a function value of type `have` (a field's type) is, as it
    /// is, a value of function type `want` (read by name without a check).
    pub(crate) fn fn_field_fits(&self, have: Ty, want: Ty) -> bool {
        have == want || have == want.non_null() || self.same_repr_subtype(have, want)
    }

    /// Whether an `any` value can be checked and converted to `t`.
    pub(crate) fn castable(&self, t: Ty) -> bool {
        self.castable_in(t, &mut Vec::new())
    }

    /// [`Self::castable`]; `seen` the array types being checked (a
    /// recursive type, `type R = (T | R)[]`, is castable when the rest of
    /// it is: its elements checked against it).
    fn castable_in(&self, t: Ty, seen: &mut Vec<Ty>) -> bool {
        let simple = |t: Ty| {
            t.is_numeric()
                || t == Ty::Bool
                || t == Ty::Str
                || t == Ty::AnyObject
                || t == Ty::AnyFunction
                || self.class_index(t).is_some()
                || t.is_structural()
        };
        if t.is_nullish() || simple(t) || t.is_literal() {
            return true;
        }
        // (A function in an array or a dictionary: one called in another way
        // becomes an adapter there, see `CastTarget::Func`. Others are
        // converted by code, see `any_to_callable`.)
        if t.signature().is_some() {
            return !seen.is_empty();
        }
        if let Some(e) = t.elem() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            // (`never[]` is `[]`: any array.)
            let ok = e.is_dynamic() || e == Ty::Never || self.castable_in(e, seen);
            seen.pop();
            return ok;
        }
        if let Some(v) = t.dict_value() {
            if seen.contains(&t) {
                return true;
            }
            seen.push(t);
            let ok = v.is_dynamic() || self.castable_in(v, seen);
            seen.pop();
            return ok;
        }
        // (A union of such types; see `cast_target_of` in `mir`.)
        // (Of the members of a recursive alias among its members, `Item |
        // null` in `Item`'s definition.)
        let t = t.flat();
        t.is_union()
            && !t.is_dynamic()
            && t.members()
                .into_iter()
                .all(|m| !m.is_union() && self.castable_in(m, seen))
    }
}

/// What stands for the name of the elements of arrays, and of the values of
/// dictionaries, in [`AnyProperties`].
const ELEMENTS: &str = "[]";
const VALUES: &str = "{}";

/// The names of the properties that code reads and writes of `any` values,
/// with the types of those it may reach once it does: a program has many
/// objects as `any` somewhere, and looks into few of their properties.
#[derive(Default)]
pub(crate) struct AnyProperties {
    /// Those of instances of classes.
    read: Names,
    written: Names,
    /// The parameters of the methods of instances of classes.
    called: Names,
}

#[derive(Default)]
struct Names {
    all: bool,
    known: HashSet<String>,
    /// By a name that is not known, the types of the properties of it.
    waiting: HashMap<String, Vec<Ty>>,
}

impl Names {
    /// `ty`, that of a property `name`, if code uses ones of the name; kept
    /// until it does otherwise.
    fn used(&mut self, name: &str, ty: Ty) -> Option<Ty> {
        if self.all || self.known.contains(name) {
            return Some(ty);
        }
        match self.waiting.get_mut(name) {
            Some(types) => types.push(ty),
            None => _ = self.waiting.insert(name.to_string(), vec![ty]),
        }
        None
    }

    /// Code uses properties `name`: the types that waited for it.
    fn note(&mut self, name: &str) -> Vec<Ty> {
        if self.all || self.known.contains(name) {
            return Vec::new();
        }
        self.known.insert(name.to_string());
        self.waiting.remove(name).unwrap_or_default()
    }

    /// Code uses properties whose names it computes.
    fn note_all(&mut self) -> Vec<Ty> {
        self.all = true;
        (std::mem::take(&mut self.waiting).into_values().flatten()).collect()
    }
}

impl AnyProperties {
    fn read(&mut self, name: &str, ty: Ty) -> Option<Ty> {
        self.read.used(name, ty)
    }

    fn written(&mut self, name: &str, ty: Ty) -> Option<Ty> {
        self.written.used(name, ty)
    }

    fn called(&mut self, name: &str, ty: Ty) -> Option<Ty> {
        self.called.used(name, ty)
    }

    /// The types of the properties `name` that are looked into, and those
    /// that are given values, now that code reads or writes them.
    fn note(&mut self, name: &str, write: bool) -> (Vec<Ty>, Vec<Ty>) {
        match write {
            true => (Vec::new(), self.written.note(name)),
            false => (self.read.note(name), Vec::new()),
        }
    }
}
