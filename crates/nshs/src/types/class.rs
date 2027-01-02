//! Classes: declaration resolution, constructors and member lookup.

use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{getter, is_symbol, own_method, own_version, setter, shown_function, MemberName},
        Diagnostic, Span,
    },
    hir::{self as hir, ExprKind, FuncId, GlobalId, LocalId, Place, Ty},
    syntax::ast::{self, Access},
    types::{
        closure, defaults::inner_defaults, hir_build::mk, synth::SynthFunc, Binding, CheckState,
        Checker, FnCtx, FuncInfo, FuncSource, GlobalInfo, RetMode,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolveState {
    Pending,
    InProgress,
    /// The fields of a class are known, not yet its methods and constructor,
    /// whose types may refer to them (`constructor(o: Partial<P>)`).
    Fields,
    Done,
}

/// The classes by the names of their fields, for
/// [`Checker::classes_with_field`].
#[derive(Default)]
pub(crate) struct ClassFields {
    /// How many of the classes were seen.
    indexed: usize,
    by_name: HashMap<String, Vec<usize>>,
    /// By the names of their members: fields, methods, and the properties
    /// of accessors (`p` for `get#p`).
    by_member: HashMap<String, Vec<usize>>,
    /// Those without members (`{}`).
    empty: Vec<usize>,
    /// Those that extend another.
    derived: Vec<usize>,
    /// The classes seen but not resolved yet.
    pending: Vec<usize>,
}

#[derive(Clone)]
pub(crate) struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub readonly: bool,
    pub access: Access,
    pub owner: usize,
    /// The class whose constructor gives it its value here: `owner`, or a
    /// subclass declaring it again.
    pub set_by: usize,
    /// The type a subclass declares it again with (`readonly kind: "a"` for
    /// `kind: string`); values of `ty` are stored, and converted when read.
    pub narrowed: Option<Ty>,
    pub span: Span,
    /// Checked initializer (its only free variable is `this`, local 0).
    pub init: Option<hir::Expr>,
    /// Index of the constructor parameter for parameter properties.
    pub param: Option<usize>,
}

impl FieldInfo {
    /// The type of the values it has in this class, where they are the
    /// stored ones.
    pub(crate) fn seen_ty(&self) -> Ty {
        let same = |t: &Ty| t.is_reference() && self.ty.is_reference();
        self.narrowed.filter(same).unwrap_or(self.ty)
    }
}

#[derive(Clone)]
pub(crate) struct MethodInfo {
    pub name: String,
    pub func: FuncId,
    pub slot: u32,
    pub owner: usize,
    pub access: Access,
    pub is_abstract: bool,
    /// Of an instance of a generic method.
    pub type_args: Option<Vec<Ty>>,
}

#[derive(Clone, Copy)]
pub(crate) enum StaticMember {
    Field {
        global: GlobalId,
        readonly: bool,
        access: Access,
        owner: usize,
    },
    Method {
        func: FuncId,
        access: Access,
        owner: usize,
    },
}

/// The fields of a class, found by their names: some have hundreds (the props
/// of a component).
#[derive(Default)]
pub(crate) struct Fields {
    list: Vec<FieldInfo>,
    /// By name, the first of that name, once looked for in many.
    places: std::cell::OnceCell<HashMap<String, usize>>,
}

impl Fields {
    fn place(&self, name: &str) -> Option<usize> {
        if self.list.len() <= 8 {
            return self.list.iter().position(|f| f.name == name);
        }
        let places = self.places.get_or_init(|| {
            let mut places = HashMap::default();
            for (i, f) in self.list.iter().enumerate() {
                places.entry(f.name.clone()).or_insert(i);
            }
            places
        });
        places.get(name).copied()
    }
}

impl FromIterator<FieldInfo> for Fields {
    fn from_iter<I: IntoIterator<Item = FieldInfo>>(fields: I) -> Self {
        fields.into_iter().collect::<Vec<_>>().into()
    }
}

impl From<Vec<FieldInfo>> for Fields {
    fn from(list: Vec<FieldInfo>) -> Self {
        Self {
            list,
            ..Self::default()
        }
    }
}

impl<'a> IntoIterator for &'a Fields {
    type Item = &'a FieldInfo;
    type IntoIter = std::slice::Iter<'a, FieldInfo>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}

impl std::ops::Deref for Fields {
    type Target = Vec<FieldInfo>;

    fn deref(&self) -> &Self::Target {
        &self.list
    }
}

impl std::ops::DerefMut for Fields {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.places.take();
        &mut self.list
    }
}

pub(crate) struct ClassInfo {
    pub name: String,
    pub ty: Ty,
    pub item: usize,
    pub parent: Option<usize>,
    pub fields: Fields,
    pub methods: Vec<MethodInfo>,
    pub vtable: Vec<FuncId>,
    pub statics: HashMap<String, StaticMember>,
    pub ctor: FuncId,
    pub ctor_access: Access,
    pub is_abstract: bool,
    pub state: ResolveState,
    /// The class of an object literal shape (no declaration).
    pub anonymous: bool,
    /// What the runtime treats instances as: set for synthesized classes;
    /// for declared ones derived in `finish_classes`.
    pub kind: hir::ClassKind,
    /// Non-empty for generic class templates, which are never resolved
    /// themselves; see `generics`.
    pub type_params: Vec<ast::TypeParam>,
    /// Type parameter bindings of a generic class instance.
    pub type_args: Vec<(String, Ty)>,
    /// The template of a generic class instance.
    pub template: Option<usize>,
    /// Generic methods, own and inherited (an override replaces the
    /// inherited entry). Their instances are created on demand.
    pub generic_methods: Vec<GenericMethod>,
    /// Slots of its vtable added for calls (see `overriding`), of methods
    /// it is the first to declare with their signature.
    pub late_slots: Vec<crate::types::overriding::LateSlot>,
    /// The operators it implements, own and inherited (see `operator`).
    pub operators: Vec<crate::types::operator::ClassOp>,
    /// The type of the properties its index signature covers, own or
    /// inherited.
    pub index: Option<Ty>,
}

/// A generic method of a class.
#[derive(Clone)]
pub(crate) struct GenericMethod {
    pub name: String,
    /// The class declaring it, and its index among the class's methods.
    pub owner: usize,
    pub mi: usize,
    pub access: Access,
    pub is_static: bool,
}

impl MethodInfo {
    pub fn as_ref(&self) -> crate::types::overriding::MethodRef<'_> {
        crate::types::overriding::MethodRef {
            name: &self.name,
            type_args: None,
            slot: self.slot,
            func: self.func,
        }
    }
}

impl ClassInfo {
    pub fn field(&self, name: &str) -> Option<(usize, &FieldInfo)> {
        let i = self.fields.place(name)?;
        Some((i, &self.fields[i]))
    }

    pub fn method(&self, name: &str) -> Option<&MethodInfo> {
        self.methods.iter().find(|m| m.name == name)
    }

    /// The getter of property `name`.
    pub fn getter(&self, name: &str) -> Option<&MethodInfo> {
        self.methods
            .iter()
            .find(|m| m.name.getter_of() == Some(name))
    }

    /// The setter of property `name`.
    pub fn setter(&self, name: &str) -> Option<&MethodInfo> {
        self.methods
            .iter()
            .find(|m| m.name.setter_of() == Some(name))
    }
}

impl<'a> Checker<'a> {
    pub(crate) fn class_decl(&self, class: usize) -> &'a ast::ClassDecl {
        let module = self.module;
        match &module.items[self.classes[class].item] {
            ast::Item::Class(c) => c,
            _ => unreachable!("class item"),
        }
    }

    /// [`Checker::class_decl`], if `class` is declared (the class of a class
    /// used as a value is not).
    pub(crate) fn declared_class(&self, class: usize) -> Option<&'a ast::ClassDecl> {
        (self.classes[class].item != usize::MAX).then(|| self.class_decl(class))
    }
}

impl Checker<'_> {
    /// First pass: one skeleton per class so that type names resolve.
    pub(crate) fn declare_class(&mut self, item: usize, c: &ast::ClassDecl) {
        self.self_names.insert(c.name.span);
        let idx = self.classes.len();
        // The prelude's `__bigint` / `__symbol` are shown as `bigint` /
        // `symbol`.
        let shown = match c.name.name.as_str() {
            "__bigint" => "bigint",
            "__symbol" => "symbol",
            n => n,
        };
        self.classes.push(ClassInfo {
            name: c.name.name.clone(),
            ty: Ty::new_class(shown),
            item,
            parent: None,
            fields: Fields::default(),
            methods: Vec::new(),
            vtable: Vec::new(),
            statics: HashMap::default(),
            ctor: FuncId(u32::MAX),
            ctor_access: Access::Public,
            is_abstract: c.is_abstract,
            state: ResolveState::Pending,
            anonymous: false,
            kind: hir::ClassKind::Plain,
            type_params: c.type_params.clone(),
            type_args: Vec::new(),
            template: None,
            generic_methods: Vec::new(),
            late_slots: Vec::new(),
            operators: Vec::new(),
            index: None,
        });
        self.declare_module_name(&c.name, Binding::Class(idx));
        let ty = self.classes[idx].ty;
        let fields: Vec<(String, ast::TypeExpr, bool)> = c
            .fields
            .iter()
            .filter(|f| !f.is_static)
            .filter_map(|f| Some((f.name.name.clone(), f.ty.clone()?, f.optional)))
            .collect();
        self.record_discriminants(ty, fields.iter().map(|(n, t, o)| (n.as_str(), t, *o)));
        for m in &c.methods {
            let Some(name) = m.name.name.accessor_of() else {
                continue;
            };
            self.note_accessor(name);
            // (What reads and sets a method the program sets, see
            // `crate::driver::{methods, prototypes}`: there is the one as
            // written.)
            let written = |o: &ast::MethodDecl| {
                o.name.name != name && shown_function(&o.name.name) == shown_function(name)
            };
            if c.methods.iter().any(written) {
                continue;
            }
            let clash = c
                .fields
                .iter()
                .any(|f| f.is_static == m.is_static && f.name.name == name)
                || c.methods
                    .iter()
                    .any(|o| o.is_static == m.is_static && o.name.name == name);
            if clash {
                self.error(
                    codes::DUPLICATE,
                    format!("`{name}` is declared both as an accessor and as a field or method"),
                    m.name.span,
                );
            }
        }
    }

    /// The static members of a generic class: shared by all its instances
    /// and kept by the template (as in TypeScript, they cannot refer to the
    /// class's type parameters, which are not bound here).
    pub(crate) fn resolve_template_statics(&mut self, idx: usize) {
        if self.classes[idx].type_params.is_empty()
            || self.classes[idx].state != ResolveState::Pending
        {
            return;
        }
        self.classes[idx].state = ResolveState::Done;
        let decl = self.class_decl(idx);
        // (Those of its base class, which this one may declare again.)
        let base = decl.extends.as_ref().map(|(name, _)| &name.name[..]);
        let mut inherited = HashMap::default();
        let mut generic = Vec::new();
        if let Some(Binding::Class(base)) = base.and_then(|n| self.type_get(n)) {
            self.resolve_class(base);
            let ns = self.class_ns(base);
            self.with_ns(ns, |this| this.resolve_template_statics(base));
            inherited.clone_from(&self.classes[base].statics);
            generic.clone_from(&self.classes[base].generic_methods);
        }
        // (First all, without their types: a type may need a class that
        // extends this one, which inherits them.)
        let mut fields = Vec::new();
        for f in decl.fields.iter().filter(|f| f.is_static) {
            let global = GlobalId(self.globals.len() as u32);
            self.globals.push(GlobalInfo {
                name: format!("{}.{}", decl.name.name, f.name.name),
                ty: None,
                span: f.span,
                maybe_unset: false,
            });
            if self.classes[idx].statics.contains_key(&f.name.name) {
                self.error(
                    codes::DUPLICATE,
                    format!("static member `{}` is declared more than once", f.name.name),
                    f.name.span,
                );
                continue;
            }
            self.classes[idx].statics.insert(
                f.name.name.clone(),
                StaticMember::Field {
                    global,
                    readonly: f.readonly,
                    access: f.access,
                    owner: idx,
                },
            );
            fields.push((global, &f.ty));
        }
        let mut methods = Vec::new();
        for (mi, m) in decl.methods.iter().enumerate().filter(|(_, m)| m.is_static) {
            if self.classes[idx].statics.contains_key(&m.name.name) {
                self.error(
                    codes::DUPLICATE,
                    format!("static member `{}` is declared more than once", m.name.name),
                    m.name.span,
                );
                continue;
            }
            if !m.type_params.is_empty() {
                self.classes[idx].generic_methods.push(GenericMethod {
                    name: m.name.name.clone(),
                    owner: idx,
                    mi,
                    access: m.access,
                    is_static: true,
                });
                continue;
            }
            let func = FuncId(self.funcs.len() as u32);
            methods.push((func, m));
            self.funcs.push(FuncInfo {
                name: format!("{}.{}", self.classes[idx].name, m.name.name),
                source: FuncSource::Method {
                    class: idx,
                    method: mi,
                },
                params: Vec::new(),
                ret: None,
                state: CheckState::Pending,
                hir: None,
                exported: false,
                this_class: None,
                class_scope: Some(idx),
                type_params: Vec::new(),
                type_args: Vec::new(),
            });
            self.classes[idx].statics.insert(
                m.name.name.clone(),
                StaticMember::Method {
                    func,
                    access: m.access,
                    owner: idx,
                },
            );
        }
        for (func, m) in methods {
            let params = self.method_params(decl, m);
            self.note_late_setter(decl, m, idx, func);
            self.note_late_defaults(idx, decl, &m.params, func);
            let ret = if m.name.name.is_setter() {
                Some(Ty::Void)
            } else {
                m.ret.as_ref().map(|t| self.resolve_type(t))
            };
            let sigs = self.pending_sigs(
                &m.params,
                m.ret.as_ref(),
                &m.overloads,
                self.classes[idx].type_args.clone(),
            );
            self.register_sigs(func, sigs);
            // (Its versions for the classes that inherited it since.)
            let versions = (self.static_versions.iter()).filter(|((of, _), _)| *of == func);
            let mut same: Vec<FuncId> = versions.map(|(_, &f)| f).collect();
            same.sort_unstable();
            for &f in &same {
                self.same_signatures(f, func);
            }
            for f in same.into_iter().chain([func]) {
                let info = &mut self.funcs[f.0 as usize];
                (info.params, info.ret) = (params.clone(), ret);
            }
        }
        for (global, ty) in fields {
            let ty = ty.as_ref().map(|t| self.resolve_type(t));
            self.globals[global.0 as usize].ty = ty;
        }
        let class = &mut self.classes[idx];
        for (name, member) in inherited {
            if !class.generic_methods.iter().any(|m| m.name == name) {
                class.statics.entry(name).or_insert(member);
            }
        }
        generic.retain(|g| {
            let own = class.generic_methods.iter().any(|m| m.name == g.name);
            g.is_static && !own && !class.statics.contains_key(&g.name)
        });
        class.generic_methods.extend(generic);
    }

    /// Whether objects of `class` are instances of `of` at run time: a
    /// subclass of it or, for a generic class `of`, of one of its
    /// instantiations (`Promise<number>` is an instance of `Promise`).
    pub(crate) fn is_instance_of(&self, mut class: usize, of: usize) -> bool {
        loop {
            if class == of || self.classes[class].template == Some(of) {
                return true;
            }
            match self.classes[class].parent {
                Some(p) => class = p,
                None => return false,
            }
        }
    }

    /// Whether values of type `t`, no instance of the generic class
    /// `template`, may be instances of it at run time: of a class it extends
    /// (a `CustomEvent` in an `Event`), or of an object type. (For a test at
    /// `span` in a program: the prelude knows its objects.)
    pub(crate) fn may_hold_instance(&mut self, t: Ty, template: usize, span: Span) -> bool {
        if self.in_prelude(span) {
            return false;
        }
        let Some(class) = self.class_index(t) else {
            return t == Ty::AnyObject || t.is_structural();
        };
        let mut at = template;
        while let Some((base, _)) = &self.class_decl(at).extends {
            let ns = self.class_ns(at);
            let Some(Binding::Class(base)) = self.with_ns(ns, |this| this.module_get(&base.name))
            else {
                return false;
            };
            if self.is_instance_of(class, base) {
                return true;
            }
            at = base;
        }
        false
    }

    pub(crate) fn is_subclass(&self, mut class: usize, of: usize) -> bool {
        loop {
            if class == of {
                return true;
            }
            match self.classes[class].parent {
                Some(p) => class = p,
                None => return false,
            }
        }
    }

    /// The resolved classes that are `class` or extend it, in order.
    pub(crate) fn subclasses(&self, class: usize) -> Vec<usize> {
        // (Of the classes that extend one.)
        let mut classes = self.indexed_classes(|f| f.derived.clone());
        classes.retain(|&c| {
            c != class && self.classes[c].state == ResolveState::Done && self.is_subclass(c, class)
        });
        if self.classes[class].state == ResolveState::Done {
            let at = classes.partition_point(|&c| c < class);
            classes.insert(at, class);
        }
        classes
    }

    /// The class of a class type.
    pub(crate) fn class_index(&self, ty: Ty) -> Option<usize> {
        let uid = ty.class()?;
        let mut ids = self.class_ids.borrow_mut();
        let (indexed, map) = &mut *ids;
        // (The classes made since the last call; the first of an id wins,
        // as a scan from the start would find it.)
        while *indexed < self.classes.len() {
            if let Some(id) = self.classes[*indexed].ty.class() {
                map.entry(id).or_insert(*indexed);
            }
            *indexed += 1;
        }
        map.get(&uid).copied()
    }

    /// The classes that may have a field `name`, in order: those resolved
    /// with one, and those not resolved yet (whose fields may change).
    pub(crate) fn classes_with_field(&self, name: &str) -> Vec<usize> {
        self.indexed_classes(|f| f.by_name.get(name).cloned().unwrap_or_default())
    }

    /// Classes among which are all with members named `names` (as
    /// [`Checker::classes_with_member_or_empty`] counts them): those with
    /// the one the fewest have. `None` without names.
    pub(crate) fn classes_with_all(&self, names: &[&str]) -> Option<Vec<usize>> {
        if names.is_empty() {
            return None;
        }
        Some(self.indexed_classes(|f| {
            let with = names.iter().map(|n| f.by_member.get(*n));
            // (None has a name the index does not know.)
            with.min_by_key(|c| c.map_or(0, Vec::len))
                .flatten()
                .cloned()
                .unwrap_or_default()
        }))
    }

    /// The classes that may have a member named one of `names` (a field,
    /// a method, an accessor's property), or none at all, in order (with
    /// those not resolved yet).
    pub(crate) fn classes_with_member_or_empty(&self, names: &[&str]) -> Vec<usize> {
        self.indexed_classes(|f| {
            let mut out = f.empty.clone();
            for n in names {
                out.extend(f.by_member.get(*n).into_iter().flatten().copied());
            }
            out
        })
    }

    /// The classes `pick` gives from the index, brought up to date, and
    /// those not resolved yet; sorted.
    fn indexed_classes(&self, pick: impl FnOnce(&ClassFields) -> Vec<usize>) -> Vec<usize> {
        let mut index = self.class_fields.borrow_mut();
        let ClassFields {
            indexed,
            by_name,
            by_member,
            empty,
            derived,
            pending,
        } = &mut *index;
        pending.extend(*indexed..self.classes.len());
        *indexed = self.classes.len();
        pending.retain(|&c| {
            let class = &self.classes[c];
            if class.state != ResolveState::Done {
                return true;
            }
            for f in &class.fields {
                by_name.entry(f.name.clone()).or_default().push(c);
                by_member.entry(f.name.clone()).or_default().push(c);
            }
            for m in &class.methods {
                by_member.entry(m.name.clone()).or_default().push(c);
                if let Some(p) = m.name.accessor_of() {
                    by_member.entry(p.to_string()).or_default().push(c);
                }
            }
            if class.fields.is_empty() && class.methods.is_empty() {
                empty.push(c);
            }
            if class.parent.is_some() {
                derived.push(c);
            }
            false
        });
        // (Classes resolve out of order, and a member may repeat.)
        let mut out = pick(&index);
        out.extend(index.pending.iter().copied());
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The interface whose type is `ty` (the first, as a scan would find).
    pub(crate) fn iface_index(&self, ty: Ty) -> Option<usize> {
        let mut ids = self.iface_ids.borrow_mut();
        let (indexed, map) = &mut *ids;
        while *indexed < self.ifaces.len() {
            map.entry(self.ifaces[*indexed].ty).or_insert(*indexed);
            *indexed += 1;
        }
        map.get(&ty).copied()
    }

    pub(crate) fn param_types(&mut self, params: &[ast::Param]) -> Vec<Ty> {
        self.param_list_types(params)
    }

    /// Whether `ty` is an object type without members (`{}`), which every
    /// value but `null` and `undefined` is.
    pub(crate) fn is_empty_object(&mut self, ty: Ty) -> bool {
        ty.is_structural()
            && ty.dict_value().is_none()
            && (self.members_of(ty))
                .is_some_and(|m| m.fields.is_empty() && m.methods.is_empty() && m.index.is_none())
    }

    /// Whether every value of `ty` is an object, array or function: a value
    /// of type `object` (not a primitive, including `bigint` and `symbol`,
    /// and not `null` / `undefined`).
    pub(crate) fn is_non_primitive(&mut self, ty: Ty) -> bool {
        if ty == Ty::Never {
            return false;
        }
        ty.members().into_iter().all(|m| match m.kind() {
            hir::TyKind::AnyObject
            | hir::TyKind::AnyFunction
            | hir::TyKind::Array(_)
            | hir::TyKind::MatchArray(_)
            | hir::TyKind::MatchGroups
            | hir::TyKind::MatchIndices(_)
            | hir::TyKind::TemplateStrings
            | hir::TyKind::Dict(_)
            | hir::TyKind::Interface(_)
            | hir::TyKind::Object(..)
            | hir::TyKind::Func(..) => true,
            hir::TyKind::Class(_) => !["__bigint", "__symbol"].into_iter().any(|p| {
                matches!(self.prelude_get(p).as_ref(),
                    Some(crate::types::Binding::Class(c)) if self.classes[*c].ty == m)
            }),
            hir::TyKind::Ext(base, _) => self.is_non_primitive(*base),
            _ => false,
        })
    }

    /// Whether every value of `ty` is a function or a class: a value of type
    /// `Function`.
    pub(crate) fn is_function(&mut self, ty: Ty) -> bool {
        let members = ty.members();
        ty != Ty::Never && (members.iter()).all(|&m| self.typeof_tag_of(m) == "function")
    }

    /// Whether `any_of` is `object` or `Function` and takes the values of
    /// `ty` as they are.
    pub(crate) fn is_any_of(&mut self, ty: Ty, any_of: Ty) -> bool {
        match any_of {
            Ty::AnyObject => self.is_non_primitive(ty),
            Ty::AnyFunction => self.is_function(ty),
            _ => false,
        }
    }

    /// The index of class type `ty` with its members resolved: types are
    /// evaluated while declarations are collected (a global's annotation
    /// may test a class declared later), so a class not resolved yet is
    /// resolved first (one being resolved is used as it is).
    pub(crate) fn resolved_class_index(&mut self, ty: Ty) -> Option<usize> {
        let c = self.class_index(ty)?;
        if self.classes[c].state == ResolveState::Pending {
            self.resolve_class(c);
        }
        Some(c)
    }

    /// Resolves members of a class (and its ancestors first). Generic
    /// templates are skipped; their instances are resolved instead.
    pub(crate) fn resolve_class(&mut self, idx: usize) {
        if !self.classes[idx].type_params.is_empty() {
            return;
        }
        let env = self.classes[idx].type_args.clone();
        let ns = self.class_ns(idx);
        self.with_ns(ns, |this| {
            this.with_type_env(&env, |this| this.resolve_class_inner(idx))
        });
    }

    fn resolve_class_inner(&mut self, idx: usize) {
        match self.classes[idx].state {
            ResolveState::Done | ResolveState::Fields => return,
            ResolveState::InProgress => {
                let span = self.class_decl(idx).name.span;
                self.error(
                    codes::NOT_A_CLASS,
                    format!("class `{}` inherits from itself", self.classes[idx].name),
                    span,
                );
                return;
            }
            ResolveState::Pending => {}
        }
        self.classes[idx].state = ResolveState::InProgress;
        let decl = self.class_decl(idx);

        // Parent.
        self.resolve_parent(idx, decl);

        let parent = self.classes[idx].parent;
        let (mut generic_methods, mut fields, mut methods, mut vtable) =
            self.inherited_members(parent);
        if let Some(parent) = parent {
            self.inherit_fields_of_this(parent, idx, &mut fields);
        }
        // Variables of the function a local class uses: hidden fields,
        // initialized first (see `localclass`).
        for name in self.captured_fields(decl, &fields) {
            fields.push(FieldInfo {
                name,
                ty: Ty::Undefined,
                readonly: true,
                access: ast::Access::Public,
                owner: idx,
                set_by: idx,
                narrowed: None,
                span: decl.name.span,
                init: None,
                param: None,
            });
        }
        let mut seen: HashMap<String, Span> = HashMap::default();
        let mut add_field = |this: &mut Self, f: FieldInfo, fields: &mut Vec<FieldInfo>| {
            // An inherited field declared again: the inherited one, with
            // the type and the value given here.
            let inherited = fields
                .iter_mut()
                .find(|g| g.name == f.name && g.owner != idx && !seen.contains_key(&f.name));
            if let Some(g) = inherited {
                seen.insert(f.name, f.span);
                g.narrowed = (f.ty != Ty::Error).then_some(f.ty);
                (g.readonly, g.access) = (f.readonly, f.access);
                (g.set_by, g.span, g.param) = (idx, f.span, f.param);
                return;
            }
            if fields.iter().any(|g| g.name == f.name) || seen.contains_key(&f.name) {
                this.error(
                    codes::DUPLICATE,
                    format!("field `{}` is already declared", f.name),
                    f.span,
                );
                return;
            }
            seen.insert(f.name.clone(), f.span);
            fields.push(f);
        };

        self.classes[idx].index = match &decl.index {
            Some(ty) => Some(self.resolve_type(ty)),
            None => parent.and_then(|p| self.classes[p].index),
        };

        // (The fields whose types use the class's members.)
        let mut own: Vec<String> = Vec::new();
        // Parameter properties.
        for (i, p) in decl.ctor.iter().flat_map(|c| &c.params).enumerate() {
            let Some((access, readonly)) = p.property else {
                continue;
            };
            let before: Vec<ast::Param> = (decl.ctor.iter().flat_map(|c| &c.params[..i]))
                .map(|p| p.param.clone())
                .collect();
            let param = std::slice::from_ref(&p.param);
            let ty = self.field_type_unless_own(idx, |c| {
                c.waiting_params(decl, |c| match &p.param {
                    ast::Param {
                        ty: None,
                        default: Some(d),
                        ..
                    } if c.waits(d, &before) => vec![Ty::Error],
                    _ => c.param_types(param),
                })[0]
            });
            let ty = ty.unwrap_or_else(|| {
                own.push(p.param.name.name.clone());
                Ty::Error
            });
            add_field(
                self,
                FieldInfo {
                    name: p.param.name.name.clone(),
                    ty,
                    readonly,
                    access,
                    owner: idx,
                    set_by: idx,
                    narrowed: None,
                    span: p.param.span,
                    init: None,
                    param: Some(i),
                },
                &mut fields,
            );
        }
        self.classes[idx].ctor_access = decl
            .ctor
            .as_ref()
            .map(|c| c.access)
            .unwrap_or(Access::Public);

        // Instance fields (initializers are checked later, see
        // `check_field_initializers`).
        for f in decl.fields.iter().filter(|f| !f.is_static) {
            let ty = match &f.ty {
                Some(t) => match self.field_type_unless_own(idx, |c| c.resolve_type(t)) {
                    Some(t) if f.optional => Ty::union([t, Ty::Undefined]),
                    Some(t) => t,
                    None => {
                        own.push(f.name.name.clone());
                        Ty::Error
                    }
                },
                None if f.init.is_some() => Ty::Error, // inferred below
                // (What the constructor gives it, as TypeScript's `any`.)
                None => Ty::Any,
            };
            add_field(
                self,
                FieldInfo {
                    name: f.name.name.clone(),
                    ty,
                    readonly: f.readonly,
                    access: f.access,
                    owner: idx,
                    set_by: idx,
                    narrowed: None,
                    span: f.name.span,
                    init: None,
                    param: None,
                },
                &mut fields,
            );
        }

        self.classes[idx].fields = fields.clone().into();
        self.classes[idx].state = ResolveState::Fields;
        for name in own {
            let ty = self.own_field_type(idx, &name);
            let Some(i) = fields.iter().position(|f| f.name == name) else {
                continue;
            };
            // (An inherited one, declared again with this type.)
            match fields[i].owner == idx {
                true => fields[i].ty = ty,
                false => fields[i].narrowed = (ty != Ty::Error).then_some(ty),
            }
            self.classes[idx].fields[i] = fields[i].clone();
        }

        // Constructor signature.
        let ctor_params: Vec<Ty> = match &decl.ctor {
            Some(c) => {
                let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
                self.waiting_params(decl, |c| c.param_types(&params))
            }
            None => match parent {
                Some(p) => self.funcs[self.classes[p].ctor.0 as usize].params.clone(),
                None => Vec::new(),
            },
        };

        // Inherit parent static members (a subclass may override them with
        // its own static declarations of the same name).
        // Those of a generic class are its template's, which all its instances
        // share.
        let template = self.classes[idx].template;
        if let Some(of) = template.or(parent) {
            if template.is_some() {
                let ns = self.class_ns(of);
                self.with_ns(ns, |this| this.resolve_template_statics(of));
            }
            let inherited = self.classes[of].statics.clone();
            self.classes[idx].statics.extend(inherited);
            if template.is_none() {
                self.inherit_statics_of_this(idx);
            }
        }
        let mut own_statics: crate::diagnostics::map::HashSet<String> =
            crate::diagnostics::map::HashSet::default();

        // Methods.
        self.resolve_methods(
            idx,
            decl,
            &seen,
            &mut own_statics,
            &mut generic_methods,
            &mut methods,
            &mut vtable,
        );
        self.check_kinds_of_members(idx, &fields, &methods, &generic_methods);
        self.inherit_into_statics(idx, &fields, &mut methods, &mut vtable);

        // Static fields become module globals.
        if template.is_none() {
            self.resolve_static_fields(idx, decl, &mut own_statics);
        }
        // (An accessor takes the place of an inherited field, and a field
        // that of accessors.)
        self.classes[idx].statics.retain(|name, _| {
            own_statics.contains(name)
                || match name.accessor_of() {
                    Some(field) => !own_statics.contains(field),
                    None => {
                        !own_statics.contains(&getter(name)) && !own_statics.contains(&setter(name))
                    }
                }
        });

        // Constructor function.
        let ctor = self.declare_ctor_func(idx, decl, ctor_params);

        // If this class declares a plain field (or parameter property) whose
        // name matches an inherited abstract property (`get#<name>` /
        // `set#<name>`), synthesize the concrete overriding getter/setter
        // thunks so virtual dispatch through the abstract base works.
        self.synthesize_field_accessors(idx, &mut methods, &mut fields, &mut vtable);

        if !decl.is_abstract {
            if let Some(m) = methods.iter().find(|m| m.is_abstract) {
                self.error(
                    codes::ABSTRACT,
                    format!(
                        "class `{}` must implement the abstract method `{}`",
                        decl.name.name, m.name
                    ),
                    decl.name.span,
                );
            }
        }
        let operators = self.class_operators(idx, decl, &methods);
        let c = &mut self.classes[idx];
        c.operators = operators;
        c.fields = fields.into();
        c.methods = methods;
        c.vtable = vtable;
        c.ctor = ctor;
        c.generic_methods = generic_methods;
        c.state = ResolveState::Done;

        // The instances of inherited generic methods that were already
        // given vtable slots.
        self.fill_inherited_slots(idx, parent);
    }

    /// Resolves the parent class of class `idx` from its `extends` clause.
    fn resolve_parent(&mut self, idx: usize, decl: &ast::ClassDecl) {
        if let Some((base, args)) = &decl.extends {
            match self.module_get(&base.name) {
                Some(Binding::Class(p)) => {
                    let p = if self.classes[p].type_params.is_empty() {
                        if let Some(a) = args.first() {
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!("class `{}` is not generic", base.name),
                                a.span(),
                            );
                        }
                        Some(p)
                    } else if args.is_empty()
                        && !crate::types::all_defaulted(&self.classes[p].type_params)
                    {
                        self.needs_type_args(base);
                        None
                    } else {
                        let ty = self.resolve_generic(base, args, base.span);
                        self.class_index(ty)
                    };
                    if let Some(p) = p {
                        self.resolve_class(p);
                        if self.classes[p].state == ResolveState::Done {
                            self.classes[idx].parent = Some(p);
                        }
                    }
                }
                _ => self.error(
                    codes::NOT_A_CLASS,
                    format!("`{}` is not a class", base.name),
                    base.span,
                ),
            }
        }
    }

    /// The members a class inherits from `parent`: its generic
    /// methods, fields (without initializers), methods and vtable.
    #[allow(clippy::type_complexity)]
    fn inherited_members(
        &self,
        parent: Option<usize>,
    ) -> (
        Vec<GenericMethod>,
        Vec<FieldInfo>,
        Vec<MethodInfo>,
        Vec<FuncId>,
    ) {
        let generic_methods: Vec<GenericMethod> = match parent {
            Some(p) => self.classes[p].generic_methods.clone(),
            None => Vec::new(),
        };
        let (fields, methods, vtable) = match parent {
            Some(p) => {
                let pc = &self.classes[p];
                (
                    pc.fields
                        .iter()
                        .map(|f| FieldInfo {
                            name: f.name.clone(),
                            ty: f.ty,
                            readonly: f.readonly,
                            access: f.access,
                            owner: f.owner,
                            set_by: f.set_by,
                            narrowed: f.narrowed,
                            span: f.span,
                            init: None,
                            param: None,
                        })
                        .collect::<Vec<_>>(),
                    pc.methods.clone(),
                    pc.vtable.clone(),
                )
            }
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        (generic_methods, fields, methods, vtable)
    }

    /// Whether `func` is a static method that uses `this`.
    pub(crate) fn uses_static_this(&self, func: FuncId) -> bool {
        match self.funcs[func.0 as usize].source {
            FuncSource::Method { class, method } => {
                self.class_decl(class).methods[method].static_this
            }
            _ => false,
        }
    }

    /// The static methods of class `idx` that use `this`, in order.
    pub(crate) fn statics_of_this(&self, idx: usize) -> Vec<(String, StaticMember, FuncId)> {
        let mut uses: Vec<(String, StaticMember, FuncId)> = Vec::new();
        for (name, member) in &self.classes[idx].statics {
            let StaticMember::Method { func, .. } = *member else {
                continue;
            };
            if self.uses_static_this(func) {
                uses.push((name.clone(), *member, func));
            }
        }
        uses.sort_by_key(|u| u.2 .0);
        uses
    }

    /// Has class `idx` its own version of each static method it inherits that
    /// uses `this`, the class it is called on.
    fn inherit_statics_of_this(&mut self, idx: usize) {
        // (Those of a local class with an object for its static members are
        // methods of that: see `inherit_into_statics`.)
        if self.class_decl(idx).statics.is_some() {
            return;
        }
        let uses = self.statics_of_this(idx);
        for (name, member, of) in uses {
            let StaticMember::Method { access, owner, .. } = member else {
                unreachable!("a method")
            };
            let member = StaticMember::Method {
                func: self.static_version(of, idx),
                access,
                owner,
            };
            self.classes[idx].statics.insert(name, member);
        }
    }

    /// The version of static method `of` whose `this` is class `receiver`.
    pub(crate) fn static_version(&mut self, of: FuncId, receiver: usize) -> FuncId {
        let info = &self.funcs[of.0 as usize];
        let FuncSource::Method { class, method } = info.source else {
            return of;
        };
        if self.static_receiver(of) == Some(receiver)
            || !self.class_decl(class).methods[method].static_this
        {
            return of;
        }
        if let Some(&f) = self.static_versions.get(&(of, receiver)) {
            return f;
        }
        let holder = self.statics_holder(receiver);
        let func = self.new_static_version(of, receiver, holder);
        self.static_versions.insert((of, receiver), func);
        func
    }

    /// A version of static method `of` whose `this` is class `receiver`,
    /// which finds what that captures in an object of class `holder`.
    pub(crate) fn new_static_version(
        &mut self,
        of: FuncId,
        receiver: usize,
        holder: Option<usize>,
    ) -> FuncId {
        let info = &self.funcs[of.0 as usize];
        let version = FuncInfo {
            name: info.name.clone(),
            source: info.source,
            params: info.params.clone(),
            // (One that was inferred is of the class it is declared in.)
            ret: self.declared_static_ret(of),
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: holder,
            class_scope: info.class_scope,
            type_params: info.type_params.clone(),
            type_args: info.type_args.clone(),
        };
        let func = FuncId(self.funcs.len() as u32);
        self.funcs.push(version);
        if let Some(&depth) = self.func_inst_depth.get(&of) {
            self.func_inst_depth.insert(func, depth);
        }
        self.same_signatures(func, of);
        self.static_receivers.insert(func, receiver);
        func
    }

    /// The return type written for static method `func`, if there is one.
    fn declared_static_ret(&self, func: FuncId) -> Option<Ty> {
        let info = &self.funcs[func.0 as usize];
        let FuncSource::Method { class, method } = info.source else {
            return info.ret;
        };
        let m = &self.class_decl(class).methods[method];
        info.ret
            .filter(|_| m.ret.is_some() || m.name.name.is_setter())
    }

    /// The class `this` is in function `id`, a static method.
    pub(crate) fn static_receiver(&self, id: FuncId) -> Option<usize> {
        let info = &self.funcs[id.0 as usize];
        let own = info.class_scope.filter(|_| info.this_class.is_none());
        self.static_receivers.get(&id).copied().or(own)
    }

    /// Has `this` in `func`, made from static method `of`, be what it is
    /// there.
    pub(crate) fn same_receiver(&mut self, func: FuncId, of: FuncId) {
        if let Some(&c) = self.static_receivers.get(&of) {
            self.static_receivers.insert(func, c);
        }
    }

    /// Reports the members of class `idx` that are of another kind than those
    /// of the same name in its base: a field and a method (other than one a
    /// field sets, see `crate::driver::methods`), an accessor and either.
    /// Code that knows an object as one of the base would not see them.
    fn check_kinds_of_members(
        &mut self,
        idx: usize,
        fields: &[FieldInfo],
        methods: &[MethodInfo],
        generic_methods: &[GenericMethod],
    ) {
        #[derive(Clone, Copy, PartialEq)]
        enum Kind {
            Field,
            Method,
            Accessor,
        }
        type Member = (String, Kind, usize);
        let members = |fields: &[FieldInfo], methods: &[MethodInfo], generic: &[GenericMethod]| {
            let fields = fields
                .iter()
                .map(|f| (f.name.clone(), Kind::Field, f.set_by));
            let generic = generic.iter().filter(|m| !m.is_static);
            let generic = generic.map(|m| (m.name.clone(), Kind::Method, m.owner));
            let methods = methods.iter().filter(|m| !m.is_abstract);
            let methods = methods.map(|m| match m.name.accessor_of() {
                Some(name) => (name.to_owned(), Kind::Accessor, m.owner),
                None => (m.name.clone(), Kind::Method, m.owner),
            });
            fields
                .chain(generic)
                .chain(methods)
                .collect::<Vec<Member>>()
        };
        let Some(parent) = self.classes[idx].parent.map(|p| &self.classes[p]) else {
            return;
        };
        let inherited = members(&parent.fields, &parent.methods, &parent.generic_methods);
        // (Those of the library's are declared by interfaces in TypeScript.)
        let library = |c: usize| {
            let file = self.class_decl(c).span.file;
            self.module.prelude_files.contains(&file)
        };
        let mut of_base: HashMap<&str, Vec<(Kind, usize)>> = HashMap::default();
        for (name, kind, owner) in inherited.iter().filter(|m| !library(m.2)) {
            of_base.entry(name).or_default().push((*kind, *owner));
        }
        let mut clashes = Vec::new();
        for (name, kind, by) in members(fields, methods, generic_methods) {
            // (A method objects may have their own of is an accessor too, in
            // the base only that when they may be without one.)
            let own = own_method(&name);
            let own = parent.fields.iter().any(|f| f.name == own);
            let of = of_base.get(&*name).filter(|_| by == idx && !own);
            let of = of.filter(|of| of.iter().all(|k| k.0 != kind));
            if let Some(&(of, owner)) = of.and_then(|of| of.first()) {
                clashes.push((name, kind, of, owner));
            }
        }
        for (name, kind, of, owner) in clashes {
            let what = |k| match k {
                Kind::Field => "a property",
                Kind::Method => "a method",
                Kind::Accessor => "an accessor",
            };
            let base = crate::types::classval::short_class_name(&self.classes[owner].name);
            let message = format!(
                "`{name}` is {} here, but {} in the base class `{base}`",
                what(kind),
                what(of)
            );
            let span = self.class_decl(idx).name.span;
            self.error(codes::TYPE_MISMATCH, message, span);
        }
    }

    /// Declares the methods of class `idx`: generic methods, static methods,
    /// and instance methods with their vtable slots.
    #[allow(clippy::too_many_arguments)]
    fn resolve_methods(
        &mut self,
        idx: usize,
        decl: &ast::ClassDecl,
        seen: &HashMap<String, Span>,
        own_statics: &mut crate::diagnostics::map::HashSet<String>,
        generic_methods: &mut Vec<GenericMethod>,
        methods: &mut Vec<MethodInfo>,
        vtable: &mut Vec<FuncId>,
    ) {
        let mut method_names: HashMap<String, Span> = HashMap::default();
        let instance = self.classes[idx].template.is_some();
        for (mi, m) in decl.methods.iter().enumerate() {
            if instance && m.is_static && m.type_params.is_empty() {
                continue; // its template's
            }
            if m.is_static {
                if !own_statics.insert(m.name.name.clone()) {
                    self.error(
                        codes::DUPLICATE,
                        format!("static member `{}` is declared more than once", m.name.name),
                        m.name.span,
                    );
                    continue;
                }
            } else if method_names
                .insert(m.name.name.clone(), m.name.span)
                .is_some()
                || seen.contains_key(&m.name.name)
            {
                self.error(
                    codes::DUPLICATE,
                    format!("member `{}` is declared more than once", m.name.name),
                    m.name.span,
                );
                continue;
            }
            if !m.type_params.is_empty() {
                // Generic: instances are created when it is called.
                if !m.is_static && methods.iter().any(|x| x.name == m.name.name) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "generic method `{}` cannot override a method that is not generic",
                            m.name.name
                        ),
                        m.name.span,
                    );
                    continue;
                }
                let g = GenericMethod {
                    name: m.name.name.clone(),
                    owner: idx,
                    mi,
                    access: m.access,
                    is_static: m.is_static,
                };
                generic_methods.retain(|x| x.name != g.name || x.is_static != g.is_static);
                generic_methods.push(g);
                continue;
            }
            if generic_methods
                .iter()
                .any(|g| g.name == m.name.name && !g.is_static && !m.is_static)
            {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!("method `{}` cannot override a generic method", m.name.name),
                    m.name.span,
                );
                continue;
            }
            let params = self.method_params(decl, m);
            let ret = if m.name.name.is_setter() {
                Some(Ty::Void)
            } else {
                m.ret.as_ref().map(|t| self.resolve_type(t))
            };
            let is_abstract = m.body.is_none();
            if is_abstract && ret.is_none() {
                self.error(
                    codes::NEEDS_RETURN_TYPE,
                    format!("abstract method `{}` needs a return type", m.name.name),
                    m.name.span,
                );
            }
            if is_abstract && !decl.is_abstract {
                self.error(
                    codes::ABSTRACT,
                    format!(
                        "abstract method `{}` is declared in class `{}`, which is not abstract",
                        m.name.name, decl.name.name
                    ),
                    m.name.span,
                );
            }
            let sigs = self.pending_sigs(
                &m.params,
                m.ret.as_ref(),
                &m.overloads,
                self.classes[idx].type_args.clone(),
            );
            let func = FuncId(self.funcs.len() as u32);
            self.note_late_setter(decl, m, idx, func);
            self.note_late_defaults(idx, decl, &m.params, func);
            self.register_sigs(func, sigs);
            self.funcs.push(FuncInfo {
                name: format!("{}.{}", self.classes[idx].name, m.name.name),
                source: if is_abstract {
                    FuncSource::AbstractMethod {
                        class: idx,
                        method: mi,
                    }
                } else {
                    FuncSource::Method {
                        class: idx,
                        method: mi,
                    }
                },
                params: params.clone(),
                ret: if is_abstract {
                    Some(ret.unwrap_or(Ty::Error))
                } else {
                    ret
                },
                state: CheckState::Pending,
                hir: None,
                exported: false,
                this_class: if m.is_static { None } else { Some(idx) },
                class_scope: Some(idx),
                type_params: Vec::new(),
                type_args: self.classes[idx].type_args.clone(),
            });
            if is_abstract {
                self.build_abstract_stub(func, idx, &params);
            }
            if m.is_static {
                own_statics.insert(m.name.name.clone());
                generic_methods.retain(|x| x.name != m.name.name || !x.is_static);
                // (For its own version of an inherited field, those of that.)
                let field = m.name.name.accessor_of().and_then(|name| {
                    let own = own_version(name);
                    (decl.fields.iter().any(|f| f.name.name == own))
                        .then(|| self.inherited_static(idx, m.name.name.as_str(), name))?
                });
                let (access, owner) = field.unwrap_or((m.access, idx));
                self.classes[idx].statics.insert(
                    m.name.name.clone(),
                    StaticMember::Method {
                        func,
                        access,
                        owner,
                    },
                );
                continue;
            }
            match methods.iter_mut().find(|x| x.name == m.name.name) {
                Some(over) => {
                    let base = over.as_ref();
                    over.slot = self.override_method(idx, vtable, base, func);
                    over.func = func;
                    over.owner = idx;
                    over.access = m.access;
                    over.is_abstract = is_abstract;
                }
                None => {
                    let slot = vtable.len() as u32;
                    vtable.push(func);
                    methods.push(MethodInfo {
                        name: m.name.name.clone(),
                        func,
                        slot,
                        owner: idx,
                        access: m.access,
                        is_abstract,
                        type_args: None,
                    });
                }
            }
        }
    }

    /// Declares the static fields of class `idx` as module globals.
    fn resolve_static_fields(
        &mut self,
        idx: usize,
        decl: &ast::ClassDecl,
        own_statics: &mut crate::diagnostics::map::HashSet<String>,
    ) {
        for f in decl.fields.iter().filter(|f| f.is_static) {
            let mut ty = f.ty.as_ref().map(|t| self.resolve_type(t));
            if let (Some(t), true) = (&mut ty, f.optional) {
                *t = Ty::union([*t, Ty::Undefined]);
            }
            self.static_index |= f.name.name == ast::STATIC_INDEX;
            let global = GlobalId(self.globals.len() as u32);
            self.globals.push(GlobalInfo {
                name: format!("{}.{}", decl.name.name, f.name.name),
                ty,
                span: f.span,
                maybe_unset: false,
            });
            if !own_statics.insert(f.name.name.clone()) {
                self.error(
                    codes::DUPLICATE,
                    format!("static member `{}` is declared more than once", f.name.name),
                    f.name.span,
                );
                continue;
            }
            self.classes[idx].statics.insert(
                f.name.name.clone(),
                StaticMember::Field {
                    global,
                    readonly: f.readonly,
                    access: f.access,
                    owner: idx,
                },
            );
        }
    }

    /// Declares the constructor function of class `idx`.
    fn declare_ctor_func(
        &mut self,
        idx: usize,
        decl: &ast::ClassDecl,
        ctor_params: Vec<Ty>,
    ) -> FuncId {
        let ovs = match &decl.ctor {
            Some(c) if !c.overloads.is_empty() => Some(self.resolve_overloads(&c.overloads)),
            _ => None,
        };
        // (Taken after resolving the overloads, which may add functions.)
        let ctor = FuncId(self.funcs.len() as u32);
        if let Some(ovs) = ovs {
            self.overloads.insert(ctor, ovs);
        }
        self.funcs.push(FuncInfo {
            name: format!("{}.constructor", self.classes[idx].name),
            source: FuncSource::Ctor { class: idx },
            params: ctor_params,
            ret: Some(Ty::Void),
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: Some(idx),
            class_scope: Some(idx),
            type_params: Vec::new(),
            type_args: self.classes[idx].type_args.clone(),
        });
        if let Some(c) = &decl.ctor {
            let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
            self.note_late_defaults(idx, decl, &params, ctor);
        }
        ctor
    }

    /// Implements inherited abstract accessors (`get#p` / `set#p`) with thunks
    /// reading or writing a plain field `p` of class `idx`.
    fn synthesize_field_accessors(
        &mut self,
        idx: usize,
        methods: &mut [MethodInfo],
        fields: &mut [FieldInfo],
        vtable: &mut [FuncId],
    ) {
        let read: Vec<String> = (methods.iter().filter(|m| !m.is_abstract))
            .filter_map(|m| Some(m.name.getter_of()?.to_owned()))
            .collect();
        for m in methods.iter_mut() {
            if !m.is_abstract {
                continue;
            }
            // (`abstract p: T` that is only read: nothing sets it, or what
            // does fails.)
            let unset = m.name.setter_of().filter(|p| read.iter().any(|r| r == p));
            if let Some(prop) = unset {
                let params = self.funcs[m.func.0 as usize].params.clone();
                m.func = self.no_setter_thunk(idx, prop, &params);
                m.is_abstract = false;
                m.owner = idx;
                vtable[m.slot as usize] = m.func;
                continue;
            }
            if let Some(prop) = m.name.getter_of() {
                if let Some((fi, f)) = fields.iter_mut().enumerate().find(|(_, f)| f.name == prop) {
                    let ret = self.funcs[m.func.0 as usize].ret.unwrap_or(Ty::Error);
                    if f.ty == Ty::Error && ret != Ty::Error {
                        f.ty = ret;
                    }
                    if f.ty == ret && ret != Ty::Error {
                        let fty = f.ty;
                        let thunk = self.make_field_accessor_thunk(idx, prop, fi, fty, false);
                        m.func = thunk;
                        m.is_abstract = false;
                        m.owner = idx;
                        vtable[m.slot as usize] = thunk;
                    }
                }
            } else if let Some(prop) = m.name.setter_of() {
                if let Some((fi, f)) = fields.iter_mut().enumerate().find(|(_, f)| f.name == prop) {
                    let pty = self.funcs[m.func.0 as usize]
                        .params
                        .first()
                        .copied()
                        .unwrap_or(Ty::Error);
                    if f.ty == Ty::Error && pty != Ty::Error {
                        f.ty = pty;
                    }
                    if !f.readonly && f.ty == pty && pty != Ty::Error {
                        let fty = f.ty;
                        let thunk = self.make_field_accessor_thunk(idx, prop, fi, fty, true);
                        m.func = thunk;
                        m.is_abstract = false;
                        m.owner = idx;
                        vtable[m.slot as usize] = thunk;
                    }
                }
            }
        }
    }

    /// Instantiates the generic method `mi` of class `owner` with type
    /// arguments `args`; a static one for the class it is called on.
    pub(crate) fn instantiate_method(
        &mut self,
        owner: usize,
        mi: usize,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<FuncId> {
        let func = self.method_instance(owner, mi, args, span)?;
        Some(match self.static_callee {
            Some(c)
                if self.funcs[func.0 as usize].this_class.is_none()
                    && self.is_subclass(c, owner) =>
            {
                self.static_version(func, c)
            }
            _ => func,
        })
    }

    fn method_instance(
        &mut self,
        owner: usize,
        mi: usize,
        args: Vec<Ty>,
        span: Span,
    ) -> Option<FuncId> {
        let decl = self.class_decl(owner);
        let m = &decl.methods[mi];
        let class_env = self.classes[owner].type_args.clone();
        let args = self.with_defaults(&m.type_params, args, &class_env);
        let args = self.with_ns(self.class_ns(owner), |this| {
            this.with_type_env(&class_env, |this| this.possible_args(&m.type_params, args))
        });
        if let Some(&f) = self.method_instances.get(&(owner, mi, args.clone())) {
            return Some(f);
        }
        let owner_depth = self.class_inst_depth.get(&owner).copied().unwrap_or(0);
        let effective_depth = self.inst_depth.max(owner_depth);
        let next_depth = effective_depth + 1;
        let owner_ns = self.class_ns(owner);
        let env = self.at_inst_depth(effective_depth, |this| {
            if !this.check_inst_depth(&m.name.name, span) {
                return None;
            }
            this.with_ns(owner_ns.clone(), |this| {
                this.with_type_env(&class_env, |this| {
                    this.type_arguments(&m.type_params, &args, &m.name.name, span)
                })
            })
        })?;
        let mut full = class_env;
        full.extend(env);
        let (params, ret, pred) = self.at_inst_depth(next_depth, |this| {
            this.with_ns(owner_ns, |this| {
                this.with_type_env(&full, |this| {
                    let params = this.param_types(&m.params);
                    let ret = m.ret.as_ref().map(|t| this.resolve_type(t));
                    let pred = this.resolve_predicate(&m.params, m.ret.as_ref());
                    (params, ret, pred)
                })
            })
        });
        let is_abstract = m.body.is_none();
        let func = FuncId(self.funcs.len() as u32);
        self.func_inst_depth.insert(func, next_depth);
        if let Some(p) = pred {
            self.predicates.insert(func, p);
        }
        self.funcs.push(FuncInfo {
            name: format!(
                "{}.{}<{}>",
                self.classes[owner].name,
                m.name.name,
                crate::types::generics::type_list(&args)
            ),
            source: if is_abstract {
                FuncSource::AbstractMethod {
                    class: owner,
                    method: mi,
                }
            } else {
                FuncSource::Method {
                    class: owner,
                    method: mi,
                }
            },
            params: params.clone(),
            ret: if is_abstract {
                Some(ret.unwrap_or(Ty::Error))
            } else {
                ret
            },
            state: CheckState::Pending,
            hir: None,
            exported: false,
            this_class: if m.is_static { None } else { Some(owner) },
            class_scope: Some(owner),
            type_params: Vec::new(),
            type_args: full,
        });
        if is_abstract {
            self.build_abstract_stub(func, owner, &params);
        }
        self.method_instances.insert((owner, mi, args), func);
        self.record_site(func, span);
        Some(func)
    }

    fn build_abstract_stub(&mut self, func: FuncId, class: usize, params: &[Ty]) {
        let info = &self.funcs[func.0 as usize];
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: self.classes[class].ty,
            boxed: false,
        }];
        locals.extend(params.iter().map(|&ty| hir::Local {
            name: "_".into(),
            ty,
            boxed: false,
        }));
        let f = hir::Function {
            name: info.name.clone(),
            params: (0..locals.len() as u32).map(hir::LocalId).collect(),
            ret: info.ret.unwrap_or(Ty::Error),
            locals,
            body: Vec::new(),
            span: Span::default(),
            captures: None,
        };
        let info = &mut self.funcs[func.0 as usize];
        info.hir = Some(f);
        info.state = CheckState::Done;
    }

    /// Checks instance field initializers of every class (after all
    /// classes are resolved) and infers unannotated field types. Before that,
    /// for a function whose result a declaration needs: of those resolved.
    pub(crate) fn check_field_initializers(&mut self) {
        self.settle_setters(None);
        // (Base classes first: a field declared again converts to the type
        // of the inherited one.)
        let ancestors = |mut idx: usize| {
            let mut n = 0;
            while let Some(p) = self.classes[idx].parent {
                (idx, n) = (p, n + 1);
            }
            n
        };
        let mut order: Vec<usize> = (0..self.classes.len()).collect();
        order.sort_by_key(|&idx| ancestors(idx));
        for &idx in &order {
            self.infer_fields(idx);
        }
        self.settle_defaults(None);
        // Subclasses copied field types before inference; refresh them.
        for idx in order {
            self.refresh_inherited_fields(idx);
        }
    }

    /// Checks the field initializers of class `idx`, unless they were or
    /// cannot be yet.
    fn infer_fields(&mut self, idx: usize) {
        let c = &self.classes[idx];
        if c.anonymous || !c.type_params.is_empty() {
            return;
        }
        let captures = self.has_captured_fields(idx);
        if self.classes[idx].template.is_some() && !captures {
            // Instances are checked when they are created.
            return;
        }
        if captures && !self.captures_known(idx) {
            // Checked at the class declaration (`bind_class_captures`).
            return;
        }
        let resolved = self.classes[idx].state == ResolveState::Done;
        if resolved && self.fields_inferred.insert(idx) {
            self.check_class_initializers(idx);
        }
    }

    /// Finds the types of the fields of class `idx` that are not known yet,
    /// for an initializer of another class that uses them.
    pub(crate) fn settle_fields(&mut self, idx: usize) {
        if !self.classes[idx].fields.iter().any(|f| f.ty == Ty::Error) {
            return;
        }
        let classes = std::iter::successors(Some(idx), |&c| self.classes[c].parent);
        let classes: Vec<usize> = classes.collect();
        let mark = self.diags.len();
        for &c in classes.iter().rev() {
            self.infer_fields(c);
            let ctor = self.classes[c].ctor;
            self.settle_default_params(ctor);
            self.refresh_inherited_fields(c);
        }
        // (Not checked again when a trial is undone.)
        if self.spec_depth > 0 {
            let of_fields = self.diags.split_off(mark);
            self.body_diags.extend(of_fields);
        }
    }

    /// Takes the types of the inherited fields of class `idx` from its
    /// parent again, inferred since they were copied.
    pub(crate) fn refresh_inherited_fields(&mut self, idx: usize) {
        let Some(p) = self.classes[idx].parent else {
            return;
        };
        if self.classes[idx].state == ResolveState::InProgress {
            return; // It has none yet.
        }
        let types: Vec<_> = (self.classes[p].fields.iter())
            .map(|f| (f.ty, f.narrowed))
            .collect();
        for (f, (ty, narrowed)) in self.classes[idx].fields.iter_mut().zip(types) {
            f.ty = ty;
            if f.set_by != idx {
                f.narrowed = narrowed;
            }
        }
        let mut fields = std::mem::take(&mut self.classes[idx].fields);
        let (inherited, _) = fields.split_at_mut(self.classes[p].fields.len());
        self.inherit_fields_of_this(p, idx, inherited);
        self.classes[idx].fields = fields;
    }

    /// The types of the fields of class `idx`, whose other members are not
    /// known yet, by name: of those without one, of their initializers.
    pub(crate) fn early_fields(&mut self, idx: usize) -> Vec<(String, Ty)> {
        let mut out = Vec::new();
        for i in 0..self.classes[idx].fields.len() {
            let f = &self.classes[idx].fields[i];
            let (name, mut ty, owner) = (f.name.clone(), f.ty, f.owner);
            if ty != Ty::Error {
                out.push((name, ty));
                continue;
            }
            // (An inherited one: as in the class that declares it.)
            let decl = self.class_decl(owner);
            let of = |d: &&ast::FieldDecl| !d.is_static && d.name.name == name;
            let init = decl.fields.iter().find(of).filter(|d| d.ty.is_none());
            if let Some(init) = init.and_then(|d| d.init.as_ref()) {
                let env = self.classes[owner].type_args.clone();
                let ns = self.class_ns(owner);
                let value = self.with_ns(ns, |c| {
                    c.with_type_env(&env, |c| c.early_value(owner, init))
                });
                ty = value.unwrap_or(Ty::Any);
            } else if owner == idx && self.classes[idx].state == ResolveState::Fields {
                // (Its type uses the class's members: that is this one.)
                ty = self.early_member(idx, &name).unwrap_or(Ty::Any);
            }
            out.push((name, ty));
        }
        out
    }

    /// Checks the instance field initializers of one class.
    pub(crate) fn check_class_initializers(&mut self, idx: usize) {
        let env = self.classes[idx].type_args.clone();
        let ns = self.class_ns(idx);
        self.with_ns(ns, |this| {
            this.with_type_env(&env, |this| this.check_class_initializers_inner(idx))
        });
    }

    fn check_class_initializers_inner(&mut self, idx: usize) {
        self.refresh_inherited_fields(idx);
        {
            let decl = self.class_decl(idx);
            // (First those that read no other field, then functions: what
            // they return may be of a field declared after them.)
            let mut fields: Vec<_> = (decl.fields.iter())
                .filter(|f| !f.is_static)
                .filter_map(|f| Some((f, f.init.as_ref()?)))
                .collect();
            fields.sort_by_key(|(_, init)| match init.kind {
                _ if !crate::types::late::uses(init, &[]) => 0,
                ast::ExprKind::Lambda(_) => 2,
                _ => 1,
            });
            for (f, init) in fields {
                let Some((fi, info)) = self.classes[idx].field(&f.name.name) else {
                    continue;
                };
                if info.set_by != idx {
                    continue;
                }
                let inherited = (info.owner != idx).then_some(info.ty);
                let declared = info.narrowed.unwrap_or(info.ty);
                let mut ctx = self.method_ctx(Some(idx), Some(idx), RetMode::Known(Ty::Void));
                let e = if f.ty.is_some() {
                    self.check_expr_coerce(&mut ctx, init, declared)
                } else {
                    // (`readonly kind = "a"` is of type `"a"`, as a `const`.)
                    self.keep_literals = f.readonly;
                    let e = self.check_expr(&mut ctx, init, None);
                    let e = self.storable(e);
                    let field = &mut self.classes[idx].fields[fi];
                    match inherited {
                        Some(_) => field.narrowed = Some(e.ty),
                        None => field.ty = e.ty,
                    }
                    e
                };
                let e = match inherited {
                    Some(ty) if self.redeclares(idx, fi) => self.coerce(e, ty),
                    _ => e,
                };
                let e = self.initializer(idx, &f.name, ctx, e);
                self.classes[idx].fields[fi].init = Some(e);
            }
            // (Those declared again without an initializer.)
            for fi in 0..self.classes[idx].fields.len() {
                let f = &self.classes[idx].fields[fi];
                if f.set_by == idx && f.owner != idx && f.init.is_none() {
                    self.redeclares(idx, fi);
                }
            }
        }
    }

    /// The initializer `value` of field `name` of class `idx`, checked in
    /// `ctx`, for its constructors: a call of a method of its own when it
    /// has variables (those of `a()?.b ?? c`).
    fn initializer(
        &mut self,
        idx: usize,
        name: &ast::Ident,
        ctx: FnCtx,
        value: hir::Expr,
    ) -> hir::Expr {
        if ctx.locals.len() == 1 || value.ty == Ty::Error {
            return value;
        }
        let (ty, span) = (value.ty, value.span);
        let method = format!("{}.{} initializer", self.classes[idx].name, name.name);
        let this = mk(
            ExprKind::Load(Place::Local(LocalId(0))),
            ctx.locals[0].ty,
            span,
        );
        let func = self.push_synth_func(SynthFunc {
            name: method.clone(),
            params: Vec::new(),
            ret: Some(ty),
            hir: Some(hir::Function {
                name: method,
                params: vec![LocalId(0)],
                ret: ty,
                locals: ctx.locals,
                body: vec![hir::Stmt::Return(Some(value))],
                span,
                captures: None,
            }),
            this_class: Some(idx),
            class_scope: Some(idx),
        });
        let args = vec![this];
        mk(ExprKind::Call { func, args }, ty, span)
    }

    /// Whether inherited field `fi`, declared again by class `idx`, has a
    /// type that converts to the inherited one (reported otherwise).
    fn redeclares(&mut self, idx: usize, fi: usize) -> bool {
        let f = &self.classes[idx].fields[fi];
        let (name, ty, span) = (f.name.clone(), f.ty, f.span);
        let narrowed = f.narrowed.unwrap_or(ty);
        if narrowed == Ty::Error || ty == Ty::Error || self.can_coerce_to(narrowed, ty) {
            return true;
        }
        self.error(
            codes::TYPE_MISMATCH,
            format!("field `{name}` has type `{narrowed}`, but `{ty}` in the base class"),
            span,
        );
        false
    }

    /// A context for checking code inside a class: `this` is local 0 when
    /// `this_class` is set.
    pub(crate) fn method_ctx(
        &self,
        this_class: Option<usize>,
        class_scope: Option<usize>,
        ret: RetMode,
    ) -> FnCtx {
        let mut ctx = FnCtx::new(ret, false, self.globals.len());
        ctx.class_scope = class_scope;
        if let Some(c) = this_class {
            ctx.this_class = Some(c);
            ctx.add_local("this", self.classes[c].ty);
        }
        ctx
    }

    /// Builds a constructor: parameter properties and field initializers
    /// run first (after `super(...)` in derived classes), then the body.
    pub(crate) fn check_ctor(&mut self, func: FuncId, class: usize) -> hir::Function {
        let decl = self.class_decl(class);
        let mut ctx = self.method_ctx(Some(class), Some(class), RetMode::Known(Ty::Void));
        ctx.in_ctor = true;
        let decls: Vec<ast::Param> = (decl.ctor.iter().flat_map(|c| &c.params))
            .map(|p| p.param.clone())
            .collect();
        if let Some(c) = &decl.ctor {
            ctx.boxed_names = closure::boxed_names(&decls, &c.body.stmts);
            ctx.assigned = closure::closure_assigned(&decls, &c.body.stmts);
            ctx.assigned_names = Some(closure::assigned_names(&decls, &c.body.stmts));
        }
        let param_tys = self.funcs[func.0 as usize].params.clone();
        let mut params = vec![hir::LocalId(0)];
        let param_names: Vec<ast::Ident> = match &decl.ctor {
            Some(c) => c.params.iter().map(|p| p.param.name.clone()).collect(),
            None => (0..param_tys.len())
                .map(|i| ast::Ident {
                    name: format!("<arg{i}>"),
                    span: decl.name.span,
                })
                .collect(),
        };
        let inner = inner_defaults(&decls);
        let mut defaults: Vec<Option<Ty>> = Vec::with_capacity(decls.len());
        for (i, (name, &ty)) in param_names.iter().zip(&param_tys).enumerate() {
            let inside = inner.get(i) == Some(&true) && ty != Ty::Error;
            defaults.push(inside.then(|| ty.without(Ty::Undefined)));
            let hidden = ast::Ident {
                name: format!("#default{i}"),
                span: name.span,
            };
            let name = if inside { &hidden } else { name };
            let local = ctx.add_local(&name.name, ty);
            params.push(local);
            self.declare_local(
                &mut ctx,
                name,
                Binding::Local {
                    id: local,
                    mutable: true,
                },
            );
        }
        ctx.scopes.push(HashMap::default());
        ctx.ctor_body_depth = ctx.scopes.len();

        // The default values computed here, and what is destructured (they
        // may use what the class captures).
        let mut body = Vec::new();
        if defaults.iter().any(Option::is_some) || decls.iter().any(|p| p.pattern.is_some()) {
            body = self.capture_stores(class);
            self.param_defaults(&mut ctx, &decls, &defaults, &mut body);
        }

        // Field setup: parameter properties, then initializers.
        let this = |ty: Ty| hir::Expr {
            kind: ExprKind::Load(Place::Local(hir::LocalId(0))),
            ty,
            span: decl.name.span,
        };
        let class_ty = self.classes[class].ty;
        let mut setup = Vec::new();
        // (What it captures first: the initializers use it.)
        let fields = &self.classes[class].fields;
        let mut order: Vec<usize> = (0..fields.len()).collect();
        order.sort_by_key(|&fi| !fields[fi].name.is_captured());
        for fi in order {
            let f = &self.classes[class].fields[fi];
            if f.set_by != class {
                continue;
            }
            let (ty, span) = (f.ty, f.span);
            let value = match (f.param, &f.init) {
                (Some(pi), _) => {
                    let local = match self.lookup(&ctx, &param_names[pi].name) {
                        Some(Binding::Local { id, .. }) => id,
                        _ => params[pi + 1],
                    };
                    let value = hir::Expr {
                        kind: ExprKind::Load(Place::Local(local)),
                        ty: ctx.locals[local.0 as usize].ty,
                        span,
                    };
                    self.coerce(value, ty)
                }
                (None, Some(init)) => init.clone(),
                (None, None) => continue,
            };
            setup.push(hir::Stmt::Expr(hir::Expr {
                kind: ExprKind::Assign {
                    place: Place::Field {
                        object: Box::new(this(class_ty)),
                        class: hir::ClassId(class as u32),
                        field: fi as u32,
                    },
                    value: Box::new(value),
                },
                ty,
                span,
            }));
        }

        let parent = self.classes[class].parent;
        match (&decl.ctor, parent) {
            (None, None) => body.extend(setup),
            (None, Some(p)) => {
                // Implicit `constructor(...args) { super(...args); }`.
                let parent_ctor = self.classes[p].ctor;
                let mut args = vec![this(self.classes[p].ty)];
                for (i, &ty) in param_tys.iter().enumerate() {
                    args.push(hir::Expr {
                        kind: ExprKind::Load(Place::Local(params[i + 1])),
                        ty,
                        span: decl.name.span,
                    });
                }
                body.push(hir::Stmt::Expr(hir::Expr {
                    kind: ExprKind::Call {
                        func: parent_ctor,
                        args,
                    },
                    ty: Ty::Void,
                    span: decl.name.span,
                }));
                body.extend(setup);
            }
            (Some(c), None) => {
                body.extend(setup);
                self.check_stmts(&mut ctx, &c.body.stmts, &mut body);
            }
            (Some(c), Some(_)) => {
                ctx.pending_setup = Some(setup);
                self.check_stmts(&mut ctx, &c.body.stmts, &mut body);
                // (A constructor that throws at once, as an ambient one
                // does, makes no instance.)
                let throws = matches!(
                    c.body.stmts.first(),
                    Some(ast::Stmt {
                        kind: ast::StmtKind::Throw(_),
                        ..
                    })
                );
                if ctx.pending_setup.is_some() && !throws {
                    self.error(
                        codes::SUPER,
                        "the constructor of a derived class must call `super(...)`",
                        c.span,
                    );
                }
            }
        }

        self.error_accessors(&mut ctx, class, decl.name.span, &mut body);

        // Every own field must be initialized.
        let assigned = top_level_this_assignments(decl.ctor.as_ref());
        for f in &self.classes[class].fields {
            if f.owner == class
                && f.param.is_none()
                && f.init.is_none()
                && !f.ty.is_nullable()
                && !assigned.contains(&f.name)
                && !f.name.is_captured()
                && !decl
                    .fields
                    .iter()
                    .any(|d| d.name.name == f.name && d.definite)
            {
                self.diags.push(
                    Diagnostic::error(
                        codes::UNINITIALIZED,
                        format!("field `{}` is not initialized", f.name),
                    )
                    .with_span(f.span)
                    .with_help(
                        "give it an initializer, or assign it with `this.name = ...` at the top \
                         level of the constructor",
                    ),
                );
            }
        }

        hir::Function {
            name: format!("{}.constructor", decl.name.name),
            params,
            ret: Ty::Void,
            locals: ctx.locals,
            body,
            span: decl.span,
            captures: None,
        }
    }

    /// `class E extends Error { get name() { return "E"; } }`, whose objects
    /// have the name as the property `Error` has it in: written there once
    /// they are made. (In JavaScript, it is found before that of
    /// `Error.prototype`. A message given is a property of the object, found
    /// before the accessor.)
    fn error_accessors(
        &mut self,
        ctx: &mut FnCtx,
        class: usize,
        span: Span,
        body: &mut Vec<hir::Stmt>,
    ) {
        let Some(error) = self.error_class() else {
            return;
        };
        if class == error || !self.is_subclass(class, error) {
            return;
        }
        let e = |kind| ast::Expr { kind, span };
        let of_this = |name: String| {
            e(ast::ExprKind::Member {
                object: Box::new(e(ast::ExprKind::This)),
                property: ast::Ident { name, span },
                optional: false,
            })
        };
        for name in ["name", "message"] {
            let get = getter(name);
            let inherited = (self.classes[class].field(name)).is_some_and(|f| f.1.owner == error);
            if !inherited || self.classes[class].method(&get).is_none() {
                continue;
            }
            let value = e(ast::ExprKind::Call {
                optional: false,
                callee: Box::new(of_this(get)),
                type_args: Vec::new(),
                args: Vec::new(),
            });
            let value = match name {
                "message" => e(ast::ExprKind::Logical {
                    op: ast::LogicalOp::Or,
                    lhs: Box::new(of_this(name.to_string())),
                    rhs: Box::new(value),
                }),
                _ => value,
            };
            let set = e(ast::ExprKind::Assign {
                op: None,
                target: Box::new(of_this(name.to_string())),
                value: Box::new(value),
            });
            let set = self.check_expr(ctx, &set, None);
            body.push(hir::Stmt::Expr(set));
        }
    }

    /// Checks member access rules.
    pub(crate) fn check_access(
        &mut self,
        ctx: &FnCtx,
        access: Access,
        owner: usize,
        name: &str,
        span: Span,
    ) {
        // Members are private to the class declaration: every instance of
        // a generic class shares it.
        let decl_of = |c: usize| self.classes[c].template.unwrap_or(c);
        // (The static members of a local class are methods of another.)
        let scope = ctx
            .class_scope
            .map(|c| self.class_of_statics(decl_of(c)).unwrap_or(c));
        let same_decl = scope.is_some_and(|c| decl_of(c) == decl_of(owner));
        let ok = match access {
            Access::Public => true,
            Access::Private => same_decl || self.is_own_version(scope, name, span),
            Access::Protected => {
                // (A static method of a generic class is in none of its
                // instances.)
                let extends = |c: usize| {
                    self.is_subclass(c, owner)
                        || !self.classes[c].type_params.is_empty()
                            && (0..self.classes.len()).any(|i| {
                                self.classes[i].template == Some(c) && self.is_subclass(i, owner)
                            })
                };
                same_decl || scope.is_some_and(extends)
            }
        };
        if !ok {
            let what = if access == Access::Private {
                "private"
            } else {
                "protected"
            };
            self.error(
                codes::ACCESS,
                format!("`{name}` is {what} to class `{}`", self.classes[owner].name),
                span,
            );
        }
    }

    /// The local class whose static members are those of `holder` (see
    /// `ast::Statics`).
    pub(crate) fn class_of_statics(&self, holder: usize) -> Option<usize> {
        let name = &self.classes[holder].name;
        match self.module_get(name.strip_suffix(ast::STATICS_CLASS)?)? {
            Binding::Class(c) => Some(c),
            _ => None,
        }
    }

    /// The access to the static field `name` that class `idx` inherits, or to
    /// its base's `accessor` for it, and the class that is of.
    fn inherited_static(&self, idx: usize, accessor: &str, name: &str) -> Option<(Access, usize)> {
        let statics = &self.classes[idx].statics;
        match statics.get(name).or_else(|| statics.get(accessor))? {
            StaticMember::Field { access, owner, .. }
            | StaticMember::Method { access, owner, .. } => Some((*access, *owner)),
        }
    }

    /// Whether the static member `name` is used at `span` by the accessors that
    /// give class `scope` its own version of it
    /// (`crate::syntax::own_when_set`).
    fn is_own_version(&self, scope: Option<usize>, name: &str, span: Span) -> bool {
        let of = |c: usize| self.classes[c].statics.get(&own_version(name));
        match scope.and_then(of) {
            Some(StaticMember::Field { global, .. }) => {
                self.globals[global.0 as usize].span == span
            }
            _ => false,
        }
    }

    /// The runtime kind of each prelude class that has one, by class index.
    fn prelude_class_kinds(&self) -> HashMap<usize, hir::ClassKind> {
        use hir::ClassKind as K;
        let named = [
            ("__bigint", K::BigInt),
            ("__symbol", K::Symbol),
            ("__ClassObject", K::Function),
            ("RegExp", K::RegExp),
            ("Generator", K::Generator),
            ("Map", K::Map),
            ("Set", K::Set),
            ("ArrayBuffer", K::ArrayBuffer),
            ("DataView", K::DataView),
        ];
        let typed = hir::TypedArrayKind::ALL
            .iter()
            .map(|&(k, n)| (n, K::TypedArray(k)));
        named
            .into_iter()
            .chain(typed)
            .filter_map(|(n, k)| match self.prelude_get(n) {
                Some(Binding::Class(c)) => Some((c, k)),
                _ => None,
            })
            .collect()
    }

    /// The runtime kind of class `c` (a subclass of a prelude class is
    /// `Plain`).
    fn class_kind(&self, c: usize, prelude: &HashMap<usize, hir::ClassKind>) -> hir::ClassKind {
        let info = &self.classes[c];
        if info.kind != hir::ClassKind::Plain {
            return info.kind;
        }
        if info
            .generic_methods
            .iter()
            .any(|m| m.name == ast::CALL_METHOD)
        {
            return hir::ClassKind::Function;
        }
        let decl = info.template.unwrap_or(c);
        prelude.get(&decl).copied().unwrap_or(hir::ClassKind::Plain)
    }

    /// Whether field `f` is only declared (see `ast::FieldDecl::declared`).
    pub(crate) fn is_declared(&self, f: &FieldInfo) -> bool {
        self.classes[f.owner].item != usize::MAX
            && (self.class_decl(f.owner).fields.iter())
                .any(|d| d.declared && !d.is_static && d.name.name == f.name)
    }

    /// Whether class `c` is one of the prelude's (not of a module of the
    /// standard library).
    pub(crate) fn is_prelude_class(&self, c: usize) -> bool {
        let c = self.classes[c].template.unwrap_or(c);
        let known = |b| matches!(b, Some(Binding::Class(p)) if p == c);
        let prelude = &self.module.prelude_files[..self.module.prelude_parts];
        self.declared_class(c)
            .is_some_and(|d| prelude.contains(&d.span.file))
            && known(self.prelude_get(&self.classes[c].name))
    }

    /// Whether field `f` is what the standard library keeps in an object:
    /// no property that JS lists (see `hir::Field::internal`). Of the web's
    /// interfaces, the classes with a `[Symbol.toStringTag]`, none is one:
    /// theirs are accessors.
    pub(crate) fn is_internal(&self, f: &FieldInfo) -> bool {
        let of_interface = || {
            let tag = getter("@@toStringTag");
            self.classes[f.owner].method(&tag).is_some()
        };
        self.in_library(f.span)
            && (f.name.starts_with('_')
                || f.access != Access::Public
                || self.is_prelude_class(f.owner)
                || of_interface())
    }

    /// See `hir::Class::error`.
    pub(crate) fn known_error(&self, c: usize) -> Option<String> {
        let chain = || std::iter::successors(Some(c), |&c| self.classes[c].parent);
        let error = self.error_class()?;
        chain().find(|&c| c == error)?;
        let known = chain().find(|&c| self.is_prelude_class(c))?;
        Some(self.classes[known].name.clone())
    }

    /// [`hir::Class::own_methods`] of class `c`.
    fn own_methods(&self, c: usize) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        if !self.lists_methods || self.classes[c].item == usize::MAX {
            return names;
        }
        // (What the standard library's classes have for themselves is not
        // there for programs.)
        let prelude = self.is_prelude_class(c);
        let internal =
            |m: &ast::MethodDecl, name: &str| m.access != Access::Public || name.starts_with("__");
        for m in self.class_decl(c).methods.iter().filter(|m| !m.is_static) {
            let name = m.name.name.accessor_of().unwrap_or(&m.name.name);
            let hidden = prelude && internal(m, name);
            if !name.starts_with('#') && !is_symbol(name) && !hidden {
                names.push(m.name.name.clone());
            }
        }
        names
    }

    /// Whether field `name` of the objects of `class` tells them from those of
    /// other classes somewhere (see [`hir::Field::tag`]).
    pub(crate) fn is_tag(&self, class: usize, name: &str) -> bool {
        let Some(of) = self.tags.get(name) else {
            return false;
        };
        let up = std::iter::successors(Some(class), |&c| self.classes[c].parent);
        up.into_iter().any(|c| of.contains(&c))
    }

    pub(crate) fn finish_classes(&self) -> Vec<hir::Class> {
        let prelude = self.prelude_class_kinds();
        let shapes = self.shape_classes.iter();
        let tuples = shapes.filter(|(shape, _)| shape.is_tuple());
        let tuples: HashMap<usize, Ty> = tuples.map(|(&shape, &c)| (c, shape)).collect();
        self.classes
            .iter()
            .enumerate()
            .map(|(i, c)| hir::Class {
                kind: self.class_kind(i, &prelude),
                tuple: tuples.get(&i).copied(),
                name: c.name.clone(),
                ty: c.ty,
                parent: c.parent.map(|p| hir::ClassId(p as u32)),
                fields: c
                    .fields
                    .iter()
                    .map(|f| hir::Field {
                        name: f.name.clone(),
                        ty: f.ty,
                        declared: self.is_declared(f),
                        internal: self.is_internal(f),
                        tag: self.is_tag(i, &f.name).then(|| f.seen_ty()),
                    })
                    .collect(),
                vtable: c.vtable.clone(),
                any_methods: (self.any_methods.get(&i)).map_or_else(Vec::new, |m| m.clone()),
                own_methods: self.own_methods(i),
                shown: self.shown_classes.get(&i).cloned(),
                is_abstract: c.is_abstract,
                error: self.known_error(i),
                viewed: self.viewed_as(i),
                key: 0,
            })
            .collect()
    }
}

/// Field names assigned as `this.name = ...` at the top level of a
/// constructor body.
fn top_level_this_assignments(ctor: Option<&ast::CtorDecl>) -> Vec<String> {
    let Some(c) = ctor else {
        return Vec::new();
    };
    // (Fields every path through the constructor assigns, as TypeScript's
    // definite assignment: both branches of an `if`, blocks; a path that
    // throws or returns makes no instance, so it assigns them all.)
    match assigned_in(&c.body.stmts) {
        Some(set) => set.into_iter().collect(),
        None => Vec::new(),
    }
}

/// The fields `this.x = ...` assigns on every path through `stmts` that
/// completes (`None`: no path completes, as after `throw`).
fn assigned_in(stmts: &[ast::Stmt]) -> Option<HashSet<String>> {
    let mut set = HashSet::default();
    for s in stmts {
        set.extend(assigned_by(s)?);
    }
    Some(set)
}

fn assigned_by(s: &ast::Stmt) -> Option<HashSet<String>> {
    match &s.kind {
        ast::StmtKind::Expr(ast::Expr {
            kind: ast::ExprKind::Assign {
                op: None, target, ..
            },
            ..
        }) => Some(match &target.kind {
            ast::ExprKind::Member {
                object, property, ..
            } if matches!(object.kind, ast::ExprKind::This) => {
                HashSet::from_iter([property.name.clone()])
            }
            _ => HashSet::default(),
        }),
        ast::StmtKind::Block(b) => assigned_in(&b.stmts),
        ast::StmtKind::If {
            then,
            else_: Some(else_),
            ..
        } => match (assigned_by(then), assigned_by(else_)) {
            (Some(a), Some(b)) => Some(a.intersection(&b).cloned().collect()),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        },
        ast::StmtKind::Throw(_) | ast::StmtKind::Return(_) => None,
        _ => Some(HashSet::default()),
    }
}
