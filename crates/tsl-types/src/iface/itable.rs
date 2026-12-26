//! Itables: which classes are used as which interfaces, and the functions
//! and fields calls and reads go to.

use tsl_diagnostics::{
    map::{HashMap, HashSet},
    names::MemberName,
    Span,
};
use tsl_hir as hir;
use tsl_hir::{ExprKind, Ty};

use super::{
    conform::{optional_field, Slot},
    Members,
};
use crate::{class::ResolveState, prof, synth::Params, Checker};

/// The names under which values of a type with members `m` have
/// properties: fields (an object literal's getter `get#n#fn` as `n`),
/// methods, and accessors (as their properties).
fn member_names(m: &Members) -> HashSet<String> {
    let mut out = HashSet::default();
    for (n, _, _) in &m.fields {
        if let Some(p) = n.getter_of().and_then(MemberName::method_of) {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    for (n, _, _) in &m.methods {
        if let Some(p) = n.accessor_of() {
            out.insert(p.to_string());
        }
        out.insert(n.clone());
    }
    out
}

/// The properties a value must have to convert to a type with members
/// `m` (see [`member_names`]): those that cannot be `undefined`, and the
/// methods.
fn required_names(m: &Members) -> Vec<String> {
    let optional = |t: Ty| t.has_member(Ty::Undefined) || matches!(t, Ty::Unknown | Ty::Any);
    let mut out: Vec<String> = m
        .fields
        .iter()
        .filter(|f| !optional(f.1))
        .map(|f| f.0.clone())
        .collect();
    for (n, ps, r) in &m.methods {
        let required = match (n.getter_of(), n.setter_of()) {
            (Some(p), _) => (!optional(*r)).then_some(p),
            (_, Some(p)) => ps.first().is_none_or(|&t| !optional(t)).then_some(p),
            _ => Some(n.as_str()),
        };
        out.extend(required.map(str::to_string));
    }
    out
}

/// For matching classes to an interface (see [`Checker::class_mismatch`]):
/// which of its members a class must have, and the others by the names of
/// the class members that decide whether a class has them. A class is
/// checked against the members it must have and those it has a member for:
/// an interface of optional members (the props of a component) has a
/// hundred of them, a class a few.
#[derive(Default)]
struct MemberIndex {
    /// The fields and methods a class without a member for them does not
    /// have.
    required: Vec<Slot>,
    /// The others, by the names of the class members for them.
    optional: HashMap<String, Vec<Slot>>,
}

/// The names of a class's members: fields, methods and accessors'
/// properties (`p` for `get#p`), each once.
fn member_names_of(c: &crate::class::ClassInfo) -> Vec<String> {
    let mut out: Vec<String> = c
        .fields
        .iter()
        .map(|f| f.name.as_str())
        .chain(
            c.methods
                .iter()
                .map(|m| m.name.accessor_of().unwrap_or(&m.name)),
        )
        .map(str::to_string)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn member_index(m: &Members) -> MemberIndex {
    let mut out = MemberIndex::default();
    for (i, (n, t, _)) in m.fields.iter().enumerate() {
        if optional_field(*t) {
            let slots = out.optional.entry(n.clone()).or_default();
            slots.push(Slot::Field(i));
        } else {
            out.required.push(Slot::Field(i));
        }
    }
    for (i, (n, ps, r)) in m.methods.iter().enumerate() {
        // (An optional property a class may not have, see
        // `class_mismatch_of`.)
        let property = if let Some(p) = n.getter_of() {
            (optional_field(*r) || r.is_nullable() && r.non_null().signature().is_some())
                .then_some(p)
        } else if let Some(p) = n.setter_of() {
            ps.first().is_some_and(|&t| optional_field(t)).then_some(p)
        } else {
            None
        };
        match property {
            // (Accessors count by their property's name, see
            // `Checker::class_member_names`.)
            Some(p) => {
                let slots = out.optional.entry(p.to_string()).or_default();
                slots.push(Slot::Method(i));
            }
            None => out.required.push(Slot::Method(i)),
        }
    }
    out
}

/// The interface methods the functions checked so far call.
#[derive(Default)]
struct CalledMethods {
    /// By interface and method.
    found: HashSet<(u32, u32)>,
    /// How many functions were looked at.
    seen: usize,
    init: bool,
}

impl CalledMethods {
    fn has(&self, at: (u32, u32)) -> bool {
        self.found.contains(&at)
    }

    /// Adds the calls of the functions made since: those not found before,
    /// `None` when there are none.
    fn add(&mut self, c: &Checker<'_>) -> Option<Vec<(u32, u32)>> {
        let mut new = Vec::new();
        let mut note = |e: &hir::Expr| {
            if let ExprKind::CallIface { iface, method, .. } = &e.kind {
                if self.found.insert((iface.0, *method)) {
                    new.push((iface.0, *method));
                }
            }
        };
        let init = c.init.iter().filter(|_| !self.init);
        for f in c.funcs[self.seen..]
            .iter()
            .filter_map(|f| f.hir.as_ref())
            .chain(init)
        {
            for s in &f.body {
                crate::hirwalk::visit_stmt(s, &mut note);
            }
        }
        self.init = true;
        self.seen = c.funcs.len();
        (!new.is_empty()).then_some(new)
    }
}

impl Checker<'_> {
    /// Records that values of built-in type `from` became values of
    /// interface `iface` at `span`.
    pub(crate) fn note_builtin_impl(&mut self, from: Ty, iface: Ty, span: Span) {
        if !self
            .builtin_impls
            .iter()
            .any(|&(t, i, _)| t == from && i == iface)
        {
            self.builtin_impls.push((from, iface, span));
        }
    }

    /// Records that arrays of type `from` are used as arrays of type `to`
    /// (and so their elements, when arrays, likewise).
    pub(crate) fn note_array_upcast(&mut self, from: Ty, to: Ty) {
        let (Some(fe), Some(te)) = (from.elem(), to.elem()) else {
            return;
        };
        if fe == te || self.array_upcasts.contains(&(from, to)) {
            return;
        }
        self.array_upcasts.push((from, to));
        self.note_array_upcast(fe, te);
    }

    /// The array types whose values may be used as arrays of type `ty`
    /// (see `note_array_upcast`), `ty` first.
    fn array_subtypes(&self, ty: Ty) -> Vec<Ty> {
        let mut out = vec![ty];
        let mut i = 0;
        while i < out.len() {
            let elem = out[i].elem();
            for &(from, to) in &self.array_upcasts {
                if elem.is_some()
                    && to.elem() == elem
                    && !out.iter().any(|t| t.elem() == from.elem())
                {
                    out.push(from);
                }
            }
            i += 1;
        }
        out
    }

    /// The interfaces values of built-in types may be values of, with the
    /// type and where it became one: those they were converted to, and
    /// those such an interface converts to.
    fn builtin_uses(&mut self, iface: Ty) -> Vec<(Ty, Span)> {
        let mut out: Vec<(Ty, Span)> = Vec::new();
        for (from, i, span) in self.builtin_impls.clone() {
            if out.iter().any(|(t, _)| *t == from) {
                continue;
            }
            if i == iface || self.structural_mismatch(i, iface) == Some(None) {
                out.push((from, span));
            }
        }
        out
    }

    /// Instantiates the prototype methods that implement the interfaces
    /// used dynamically for the built-in types converted to interfaces;
    /// returns whether any new function was created (to be checked).
    pub(crate) fn instantiate_builtin_impls(&mut self) -> bool {
        let before = self.funcs.len();
        for ty in self.used_ifaces.clone() {
            let Some(members) = self.members_of(ty) else {
                continue;
            };
            for (from, _) in self.builtin_uses(ty) {
                if self.builtin_mismatch(from, &members) != Some(None) {
                    continue;
                }
                for (n, _, _) in &members.methods {
                    self.proto_method_for(from, n).expect("matched method");
                }
            }
        }
        self.funcs.len() > before
    }

    /// The classes that get an itable for an interface of `members`, with
    /// its members each has one of its own for or must have (the others are
    /// optional and absent).
    fn itable_classes(
        &mut self,
        members: &Members,
        index: &MemberIndex,
    ) -> Vec<(usize, Vec<Slot>)> {
        let saved = (
            std::mem::replace(&mut self.absent_ok, true),
            std::mem::replace(&mut self.quiet_mismatch, true),
        );
        let out = self.itable_classes_(members, index);
        (self.absent_ok, self.quiet_mismatch) = saved;
        out
    }

    fn itable_classes_(
        &mut self,
        members: &Members,
        index: &MemberIndex,
    ) -> Vec<(usize, Vec<Slot>)> {
        // (A class matches only with every member it must have: those with
        // the one the fewest classes have. An accessor's may be a field or a
        // method of its property's name, a method's a field.)
        let required: Vec<&str> = index
            .required
            .iter()
            .map(|&slot| match slot {
                Slot::Field(i) => members.fields[i].0.as_str(),
                Slot::Method(i) => {
                    let name = members.methods[i].0.as_str();
                    let accessor = name.accessor_of();
                    accessor.unwrap_or(name)
                }
            })
            .filter(|n| *n != "#new")
            .collect();
        let candidates: Vec<usize> = match self.classes_with_all(&required) {
            Some(classes) => classes,
            // Of optional properties only (a "weak type", as the props of a
            // component or a style): the classes with one of them, or with
            // no members (`{}`), as TypeScript allows to convert. (Others
            // given the type by `as` are read by name, without an itable.)
            None if index.required.is_empty()
                && members.ctor.is_none()
                && members.generic.is_empty() =>
            {
                let all: Vec<&str> = index.optional.keys().map(String::as_str).collect();
                self.classes_with_member_or_empty(&all)
            }
            None => (0..self.classes.len()).collect(),
        };
        let verify = std::env::var_os("TSL_VERIFY_ITABLES").is_some();
        let mut names = std::mem::take(&mut self.class_member_names);
        let mut out = Vec::new();
        if verify && !required.is_empty() {
            for class in 0..self.classes.len() {
                let c = &self.classes[class];
                let skip =
                    c.is_abstract || c.state != ResolveState::Done || !c.type_params.is_empty();
                if !skip && !candidates.contains(&class) {
                    assert!(
                        self.class_mismatch(class, members).is_some(),
                        "class `{}` matches an interface it has not the members of",
                        self.classes[class].name
                    );
                }
            }
        }
        for class in candidates {
            let c = &self.classes[class];
            if c.is_abstract || c.state != ResolveState::Done || !c.type_params.is_empty() {
                continue;
            }
            let mut only = index.required.clone();
            for n in names.entry(class).or_insert_with(|| member_names_of(c)) {
                if let Some(slots) = index.optional.get(n) {
                    only.extend(slots);
                }
            }
            only.sort_unstable();
            let ok = self
                .class_mismatch_of(class, members, Some(&only))
                .is_none();
            if verify && ok != self.class_mismatch(class, members).is_none() {
                panic!(
                    "class `{}` matches an interface on some members only",
                    self.classes[class].name
                );
            }
            if ok {
                out.push((class, only));
            }
        }
        self.class_member_names = names;
        out
    }

    /// Which of the interfaces `used` are open: one of `opened`, or one
    /// a value of them converts to. (A conversion needs every property
    /// the target requires: pairs without one are not tried, a trial
    /// costing as much as a failed conversion with its message.
    /// `TSL_VERIFY_OPEN` tries them all, to check that.)
    fn open_ifaces(&mut self, used: &[Ty], opened: &[Ty]) -> Vec<bool> {
        let verify = std::env::var_os("TSL_VERIFY_OPEN").is_some();
        let names: Vec<Option<HashSet<String>>> = opened
            .iter()
            .map(|&t| self.members_of(t).map(|m| member_names(&m)))
            .collect();
        let mut out = Vec::with_capacity(used.len());
        for &u in used {
            let required = self.members_of(u).map(|m| required_names(&m));
            let mut open = false;
            for (k, &t) in opened.iter().enumerate() {
                let may = match (&required, &names[k]) {
                    (Some(req), Some(have)) => req.iter().all(|n| have.contains(n)),
                    _ => true,
                };
                let fits = t == u || (may && self.can_coerce_to(t, u));
                if verify && !may && t != u && self.can_coerce_to(t, u) {
                    panic!("`{t}` converts to `{u}` without all of its required properties");
                }
                if fits {
                    open = true;
                    if !verify {
                        break;
                    }
                }
            }
            out.push(open);
        }
        out
    }

    /// Instantiates the generic methods that implement the generic
    /// interface methods called so far, in every class that gets an itable;
    /// returns whether any new function was created (to be checked).
    pub(crate) fn instantiate_iface_generics(&mut self) -> bool {
        let before = self.funcs.len();
        for ty in self.used_ifaces.clone() {
            let Some(idx) = self.iface_index(ty) else {
                continue;
            };
            let insts = self.ifaces[idx].generic_instances.clone();
            if insts.is_empty() {
                continue;
            }
            let members = self.members_of(ty).unwrap_or_default();
            for (class, _) in self.itable_classes(&members, &member_index(&members)) {
                for (name, tys, _, _) in &insts {
                    self.class_generic_instance(class, name, tys);
                }
            }
        }
        self.funcs.len() > before
    }

    /// Class `class`'s instance of its generic method `name` for `tys`.
    fn class_generic_instance(
        &mut self,
        class: usize,
        name: &str,
        tys: &[Ty],
    ) -> Option<hir::FuncId> {
        let g = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == name && !g.is_static)
            .cloned()?;
        let span = self.class_decl(g.owner).methods[g.mi].name.span;
        self.instantiate_method(g.owner, g.mi, tys.to_vec(), span)
    }

    /// Interfaces and itables of the program: every class that matches an
    /// interface accessed dynamically gets an itable for it.
    pub(crate) fn finish_ifaces(&mut self) -> (Vec<hir::Iface>, Vec<hir::ITable>) {
        // (The classes and types are complete.)
        self.field_fits = Some(HashMap::default());
        let mut ifaces = Vec::new();
        let mut itables = Vec::new();
        // The object types of functions' parameters: a function called by
        // reflection (read from an `any`) converts its arguments to them.
        let params: Vec<Ty> = self
            .funcs
            .iter()
            .filter(|f| f.hir.is_some())
            .flat_map(|f| f.params.iter().copied())
            .collect();
        let mut seen = tsl_diagnostics::map::HashSet::default();
        let mut todo = params;
        prof("interfaces: parameters", || {
            while let Some(x) = todo.pop() {
                if !seen.insert(x) {
                    continue;
                }
                for m in x.flat().members() {
                    if let Some(e) = m.elem() {
                        todo.push(e);
                    } else if m.is_structural() && m.signature().is_none() && !m.is_nullish() {
                        self.iface_id(m);
                    }
                }
            }
        });
        let opened_started = std::time::Instant::now();
        // The object types in the properties of open interfaces (read by
        // name, so checked at run time against their types: `Close[]`
        // checks its elements against `Close`'s interface).
        let mut k = 0;
        while k < self.opened_ifaces.len() {
            let t = self.opened_ifaces[k];
            k += 1;
            let members = self.members_of(t).unwrap_or_default();
            // (Function-typed properties: adapters for values from dynamic
            // objects, see `hir::Iface::field_adapters`.)
            let fn_props: Vec<Ty> = members
                .fields
                .iter()
                .map(|f| f.1)
                .chain(
                    members
                        .methods
                        .iter()
                        .filter(|m| m.0.is_getter() && m.1.is_empty())
                        .map(|m| m.2),
                )
                .filter(|&p| self.read_by_adapter(p))
                .collect();
            for p in fn_props {
                self.any_to_callable(p);
            }
            self.register_nested_ifaces(members.fields.iter().map(|f| f.1).collect());
        }
        // The object types in the optional properties of all of them: those
        // a class does not have, or has of a narrower type, are read by name
        // (`hir::ABSENT_FIELD`, `opt_method_getter_thunk`), and checked.
        let mut k = 0;
        while k < self.used_ifaces.len() {
            let t = self.used_ifaces[k];
            k += 1;
            let members = self.members_of(t).unwrap_or_default();
            let optional: Vec<Ty> = members
                .fields
                .iter()
                .map(|f| f.1)
                .chain(
                    members
                        .methods
                        .iter()
                        .filter(|m| m.0.is_getter() && m.1.is_empty())
                        .map(|m| m.2),
                )
                .filter(|&t| optional_field(t))
                .collect();
            self.register_nested_ifaces(optional);
        }
        tsl_diagnostics::timing::add("interfaces: opened", opened_started.elapsed());
        let used = self.used_ifaces.clone();
        // Open interfaces: those an `as` gave to objects without all of
        // their members, and those such values convert to.
        let opened = self.opened_ifaces.clone();
        let open: Vec<bool> = prof("interfaces: open", || self.open_ifaces(&used, &opened));
        if crate::timing_on() {
            eprintln!(
                "timing     interfaces: {} used, {} opened, {} classes",
                used.len(),
                opened.len(),
                self.classes.len()
            );
        }
        // Only the methods (and accessors) that some call names get their
        // functions: an object type of many optional properties is one of
        // hundreds of classes, and an accessor for each of both would be
        // most of the program.
        let mut called = CalledMethods::default();
        called.add(self);
        let unused = self.unused_entry();
        // The entries left out so far: by interface and method, the
        // itables of the classes with a member of their own for it.
        let mut left_out: HashMap<(u32, u32), Vec<u32>> = HashMap::default();
        let mut itables_of: Vec<std::ops::Range<usize>> = Vec::new();
        for (k, ty) in used.iter().enumerate() {
            let first_itable = itables.len();
            let members = prof("interfaces: members", || {
                self.members_of(*ty).unwrap_or_default()
            });
            let insts = self
                .iface_index(*ty)
                .map(|i| self.ifaces[i].generic_instances.clone())
                .unwrap_or_default();
            // (Function-typed fields: the classes that hold such values.)
            let holders = |this: &Self, n: &str, t: Ty| -> Option<Vec<u32>> {
                this.read_by_adapter(t).then(|| {
                    this.classes_with_field(n)
                        .into_iter()
                        .filter(|&c| {
                            this.classes[c]
                                .field(n)
                                .map(|(_, f)| f.ty)
                                .is_some_and(|h| this.fn_field_fits(h, t))
                        })
                        .map(|c| c as u32)
                        .collect()
                })
            };
            // (By member: the classes holding its function values.)
            type Holders = Vec<Option<Vec<u32>>>;
            let (field_classes, getter_classes): (Holders, Holders) =
                prof("interfaces: holders", || {
                    (
                        members
                            .fields
                            .iter()
                            .map(|(n, t, _)| holders(self, n, *t))
                            .collect(),
                        members
                            .methods
                            .iter()
                            .map(|(n, _, r)| n.getter_of().and_then(|p| holders(self, p, *r)))
                            .collect(),
                    )
                });
            let adapter = |this: &Self, held: &Option<Vec<u32>>, t: Ty| {
                held.as_ref()
                    .filter(|_| open[k])
                    .and_then(|_| this.any_casts.get(&t).copied())
            };
            let field_adapters = members
                .fields
                .iter()
                .zip(&field_classes)
                .map(|((_, t, _), held)| adapter(self, held, *t))
                .collect();
            let getter_adapters = members
                .methods
                .iter()
                .zip(&getter_classes)
                .map(|((_, _, r), held)| adapter(self, held, *r))
                .collect();
            ifaces.push(hir::Iface {
                field_classes,
                getter_classes,
                field_adapters,
                getter_adapters,
                method_sigs: members
                    .methods
                    .iter()
                    .map(|(n, ps, r)| (ps.clone(), *r, members.rest_methods.contains(n)))
                    .chain(insts.iter().map(|(_, _, ps, r)| (ps.clone(), *r, false)))
                    .collect(),
                open: open[k],
                ty: *ty,
                fields: members
                    .fields
                    .iter()
                    .map(|(n, t, _)| hir::Field {
                        name: n.clone(),
                        ty: *t,
                    })
                    .collect(),
                methods: members
                    .methods
                    .iter()
                    .map(|m| m.0.clone())
                    .chain(
                        insts.iter().map(|(n, tys, _, _)| {
                            format!("{n}<{}>", crate::generics::type_list(tys))
                        }),
                    )
                    .collect(),
            });
            let match_started = std::time::Instant::now();
            let classes = prof("interfaces: matching classes", || {
                self.itable_classes(&members, &member_index(&members))
            });
            if crate::timing_on() && match_started.elapsed().as_millis() >= 100 {
                eprintln!(
                    "timing     slow match: {:.1} ms, {} classes, {} fields, {} methods: {}",
                    match_started.elapsed().as_secs_f64() * 1000.0,
                    classes.len(),
                    members.fields.len(),
                    members.methods.len(),
                    ty
                );
            }
            let itables_started = std::time::Instant::now();
            // (The entries of the members a class does not have, shared by
            // all: made when first needed.)
            let mut absent: Vec<Option<hir::FuncId>> = vec![None; members.methods.len()];
            for (class, own) in classes {
                let generic: Vec<hir::FuncId> = insts
                    .iter()
                    .filter_map(|(n, tys, _, _)| self.class_generic_instance(class, n, tys))
                    .collect();
                let mut fields = vec![hir::ABSENT_FIELD; members.fields.len()];
                let mut entries = vec![None; members.methods.len()];
                for slot in own {
                    match slot {
                        Slot::Field(i) => {
                            let (n, t, _) = &members.fields[i];
                            if let Some((k, f)) = self.classes[class].field(n) {
                                if f.ty.within(*t) {
                                    fields[i] = k as u32;
                                }
                            }
                        }
                        Slot::Method(i) => {
                            let at = (k as u32, i as u32);
                            entries[i] = Some(if called.has(at) {
                                self.itable_entry(class, &members.methods[i])
                            } else {
                                left_out.entry(at).or_default().push(itables.len() as u32);
                                unused
                            });
                        }
                    }
                }
                let mut methods = Vec::with_capacity(entries.len() + generic.len());
                for (i, own) in entries.into_iter().enumerate() {
                    methods.push(match own.or(absent[i]) {
                        Some(f) => f,
                        None if !called.has((k as u32, i as u32)) => unused,
                        None => {
                            let f = self.itable_entry(class, &members.methods[i]);
                            *absent[i].insert(f)
                        }
                    });
                }
                methods.extend(generic);
                itables.push(hir::ITable {
                    class: hir::Implementor::Class(hir::ClassId(class as u32)),
                    iface: hir::IfaceId(k as u32),
                    fields,
                    methods,
                });
            }
            tsl_diagnostics::timing::add("interfaces: class itables", itables_started.elapsed());
            // Built-in values: one itable per type (readonly arrays share
            // the itable of their mutable type, see `tsl_mir::ArrayType`).
            let mut seen: Vec<Option<Ty>> = Vec::new();
            let uses = prof("interfaces: builtin uses", || self.builtin_uses(*ty));
            for (from, _) in uses {
                if self.builtin_mismatch(from, &members) != Some(None) {
                    continue;
                }
                let methods: Vec<hir::FuncId> = members
                    .methods
                    .iter()
                    .map(|(n, _, _)| self.proto_method_for(from, n).expect("matched method"))
                    .collect();
                // Arrays used as arrays of `from` run its implementation.
                for t in self.array_subtypes(from) {
                    if seen.contains(&t.elem()) {
                        continue;
                    }
                    seen.push(t.elem());
                    itables.push(hir::ITable {
                        class: hir::Implementor::Builtin(t),
                        iface: hir::IfaceId(k as u32),
                        fields: Vec::new(),
                        methods: methods.clone(),
                    });
                }
            }
            itables_of.push(first_itable..itables.len());
        }
        // (The functions made call more: usually none.)
        while let Some(more) = called.add(self) {
            for (k, i) in more {
                let Some(ty) = used.get(k as usize) else {
                    continue;
                };
                let members = self.members_of(*ty).unwrap_or_default();
                let Some(method) = members.methods.get(i as usize) else {
                    continue;
                };
                let own = left_out.remove(&(k, i)).unwrap_or_default();
                let mut absent = None;
                for t in itables_of[k as usize].clone() {
                    let hir::Implementor::Class(class) = itables[t].class else {
                        continue;
                    };
                    let class = class.0 as usize;
                    itables[t].methods[i as usize] = if own.binary_search(&(t as u32)).is_ok() {
                        self.itable_entry(class, method)
                    } else {
                        *absent.get_or_insert_with(|| self.itable_entry(class, method))
                    };
                }
            }
        }
        self.drop_uncalled(&called, &mut ifaces, &mut itables);
        if crate::timing_on() {
            eprintln!(
                "timing     interfaces: {} itables, {} entries",
                itables.len(),
                itables.iter().map(|t| t.methods.len()).sum::<usize>()
            );
        }
        (ifaces, itables)
    }

    /// Leaves the methods no call names out of the itables: each
    /// interface has those called first, and its itables only these.
    fn drop_uncalled(
        &mut self,
        called: &CalledMethods,
        ifaces: &mut [hir::Iface],
        itables: &mut [hir::ITable],
    ) {
        fn reorder<T>(list: &mut Vec<T>, order: &[u32]) {
            let mut old: Vec<Option<T>> = std::mem::take(list).into_iter().map(Some).collect();
            list.extend(
                order
                    .iter()
                    .map(|&i| old[i as usize].take().expect("each once")),
            );
        }
        // By interface: the methods in their new order (`None`: as they
        // were), and how many are called.
        let orders: Vec<Option<(Vec<u32>, usize)>> = ifaces
            .iter()
            .enumerate()
            .map(|(k, i)| {
                // (Instances of generic methods come after the others, and
                // a class may have fewer.)
                let generic = self
                    .iface_index(i.ty)
                    .is_some_and(|i| !self.ifaces[i].generic_instances.is_empty());
                let (mut order, rest): (Vec<u32>, Vec<u32>) =
                    (0..i.methods.len() as u32).partition(|&m| called.has((k as u32, m)));
                let n_called = order.len();
                order.extend(rest);
                (!generic).then_some((order, n_called))
            })
            .collect();
        for (i, order) in ifaces.iter_mut().zip(&orders) {
            if let Some((order, _)) = order {
                reorder(&mut i.methods, order);
                reorder(&mut i.method_sigs, order);
                reorder(&mut i.getter_classes, order);
                reorder(&mut i.getter_adapters, order);
            }
        }
        for t in itables {
            if let Some((order, n)) = &orders[t.iface.0 as usize] {
                t.methods = order[..*n].iter().map(|&m| t.methods[m as usize]).collect();
            }
        }
        // The calls name them by their new places.
        let places: Vec<Option<Vec<u32>>> = orders
            .into_iter()
            .map(|o| {
                let (order, _) = o?;
                let mut places = vec![0; order.len()];
                for (to, from) in order.into_iter().enumerate() {
                    places[from as usize] = to as u32;
                }
                Some(places)
            })
            .collect();
        let mut to_new = |e: &mut hir::Expr| {
            if let ExprKind::CallIface { iface, method, .. } = &mut e.kind {
                if let Some(Some(places)) = places.get(iface.0 as usize) {
                    *method = places[*method as usize];
                }
            }
        };
        let funcs = self.funcs.iter_mut().filter_map(|f| f.hir.as_mut());
        for f in funcs.chain(&mut self.init) {
            for s in &mut f.body {
                crate::hirwalk::visit_stmt_mut(s, &mut to_new);
            }
        }
    }

    /// The entry of the interface methods no call names: never called.
    fn unused_entry(&mut self) -> hir::FuncId {
        let params = Params::function(&[], Span::default());
        let body = vec![hir::Stmt::Return(None)];
        self.build_func("<unused>".into(), params, Ty::Void, body, &[])
    }

    /// The function of class `class` for interface method `(n, params, ret)`,
    /// which it has (`class_mismatch`).
    fn itable_entry(
        &mut self,
        class: usize,
        (n, params, ret): &(String, Vec<Ty>, Ty),
    ) -> hir::FuncId {
        if let Some(m) = self.classes[class].method(n) {
            let f = m.func;
            if self.funcs[f.0 as usize].params.len() < params.len() {
                self.fewer_params_thunk(class, f, params, *ret)
            } else {
                f
            }
        } else if let Some(prop) = n.getter_of() {
            if let Some((fi, f)) = self.classes[class].field(prop) {
                let fty = f.ty;
                if fty == *ret {
                    self.make_field_accessor_thunk(class, prop, fi, fty, false)
                } else {
                    self.converting_field_thunk(class, prop, fi, fty, *ret, false)
                        .expect("a getter converts (`class_mismatch`)")
                }
            } else {
                self.opt_method_getter_thunk(class, prop, *ret)
            }
        } else if let Some(prop) = n.setter_of() {
            match self.classes[class].field(prop) {
                Some((fi, f)) if f.ty == params[0] => {
                    let fty = f.ty;
                    self.make_field_accessor_thunk(class, prop, fi, fty, true)
                }
                Some((fi, f)) => {
                    let fty = f.ty;
                    self.converting_field_thunk(class, prop, fi, fty, params[0], true)
                        .unwrap_or_else(|| self.no_setter_thunk(class, prop, params))
                }
                None if self.has_member_named(class, prop) => {
                    self.no_setter_thunk(class, prop, params)
                }
                None => self.dyn_setter_thunk(class, prop, params[0]),
            }
        } else {
            unreachable!("matched method `{n}`")
        }
    }

    /// Whether the object types an `any` value converted to `t` is checked
    /// against (its members', elements', ...) are interfaces already (as
    /// the conversion needs; those registered while interfaces are
    /// finished are not).
    pub(super) fn cast_ifaces_known(&self, t: Ty) -> bool {
        let mut todo = vec![t];
        let mut seen = Vec::new();
        while let Some(x) = todo.pop() {
            if seen.contains(&x) {
                continue;
            }
            seen.push(x);
            for m in x.without_ext().flat().members() {
                if let Some(e) = m.elem() {
                    todo.push(e);
                } else if let Some(v) = m.dict_value() {
                    todo.push(v);
                } else if let Some(es) = m.tuple_fields() {
                    todo.extend(es);
                } else if m.is_structural()
                    && m.signature().is_none()
                    && !m.is_nullish()
                    && !self.used_iface_ids.contains_key(&m)
                {
                    return false;
                }
            }
        }
        true
    }

    /// Registers the object types in `types` (their members', elements',
    /// tuples' elements) as interfaces, for values read by name and checked
    /// against them.
    fn register_nested_ifaces(&mut self, mut todo: Vec<Ty>) {
        let mut seen = Vec::new();
        while let Some(x) = todo.pop() {
            if seen.contains(&x) {
                continue;
            }
            seen.push(x);
            for m in x.flat().members() {
                if let Some(e) = m.elem() {
                    todo.push(e);
                } else if let Some(es) = m.tuple_fields().filter(|_| m.tuple_array().is_some()) {
                    todo.extend(es);
                } else if m.is_structural() && m.signature().is_none() && !m.is_nullish() {
                    self.iface_id(m);
                }
            }
        }
    }
}
