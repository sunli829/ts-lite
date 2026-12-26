//! Classes: declaration resolution, constructors and member lookup.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, GlobalId, Place, Ty};
use tsl_syntax::ast::{self, Access};

use crate::{
    expr::mk, Binding, CheckState, Checker, FnCtx, FuncInfo, FuncSource, GlobalInfo, RetMode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolveState {
    Pending,
    InProgress,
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

pub(crate) struct FieldInfo {
    pub name: String,
    pub ty: Ty,
    pub readonly: bool,
    pub access: Access,
    pub owner: usize,
    pub span: Span,
    /// Checked initializer (its only free variable is `this`, local 0).
    pub init: Option<hir::Expr>,
    /// Index of the constructor parameter for parameter properties.
    pub param: Option<usize>,
}

#[derive(Clone)]
pub(crate) struct MethodInfo {
    pub name: String,
    pub func: FuncId,
    pub slot: u32,
    pub owner: usize,
    pub access: Access,
    pub is_abstract: bool,
}

/// A vtable entry taking calls with the signature of method `base` to
/// method `func` of class `class`, which overrides it with another
/// signature and is in slot `slot`.
pub(crate) struct OverrideThunk {
    pub thunk: FuncId,
    pub class: usize,
    pub base: FuncId,
    pub func: FuncId,
    pub slot: u32,
    pub span: Span,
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

pub(crate) struct ClassInfo {
    pub name: String,
    pub ty: Ty,
    pub item: usize,
    pub parent: Option<usize>,
    pub fields: Vec<FieldInfo>,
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
    /// For a class that declares a generic instance method first in its
    /// hierarchy: the vtable slot of each instance of it, by method name
    /// and type arguments. The slot is the same in every subclass.
    pub generic_slots: Vec<(String, Vec<Ty>, u32)>,
    /// For a class that declares a method with default parameter values
    /// first in its hierarchy: the vtable slot of the fillers for calls
    /// giving some of the arguments, by method name and number of given
    /// arguments (see `defaults`).
    pub filler_slots: Vec<(String, usize, u32)>,
    /// The operators it implements, own and inherited (see `operator`).
    pub operators: Vec<crate::operator::ClassOp>,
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

impl ClassInfo {
    pub fn field(&self, name: &str) -> Option<(usize, &FieldInfo)> {
        self.fields.iter().enumerate().find(|(_, f)| f.name == name)
    }

    pub fn method(&self, name: &str) -> Option<&MethodInfo> {
        self.methods.iter().find(|m| m.name == name)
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
}

impl Checker<'_> {
    /// First pass: one skeleton per class so that type names resolve.
    pub(crate) fn declare_class(&mut self, item: usize, c: &ast::ClassDecl) {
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
            fields: Vec::new(),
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
            generic_slots: Vec::new(),
            filler_slots: Vec::new(),
            operators: Vec::new(),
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
            let Some(name) = m
                .name
                .name
                .strip_prefix("get#")
                .or_else(|| m.name.name.strip_prefix("set#"))
            else {
                continue;
            };
            self.accessor_names.insert(name.to_string());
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
            let params = self.param_types(&m.params);
            let ret = if m.name.name.starts_with("set#") {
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
            let func = FuncId(self.funcs.len() as u32);
            self.register_sigs(func, sigs);
            self.funcs.push(FuncInfo {
                name: format!("{}.{}", self.classes[idx].name, m.name.name),
                source: FuncSource::Method {
                    class: idx,
                    method: mi,
                },
                params,
                ret,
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
        for f in decl.fields.iter().filter(|f| f.is_static) {
            let ty = f.ty.as_ref().map(|t| self.resolve_type(t));
            let global = GlobalId(self.globals.len() as u32);
            self.globals.push(GlobalInfo {
                name: format!("{}.{}", decl.name.name, f.name.name),
                ty,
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
        }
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
                if let Some(p) = m
                    .name
                    .strip_prefix("get#")
                    .or_else(|| m.name.strip_prefix("set#"))
                {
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

    /// Whether every value of `ty` is an object, array or function: a value
    /// of type `object` (not a primitive, including `bigint` and `symbol`,
    /// and not `null` / `undefined`).
    pub(crate) fn is_non_primitive(&mut self, ty: Ty) -> bool {
        if ty == Ty::Never {
            return false;
        }
        ty.members().into_iter().all(|m| match m.kind() {
            hir::TyKind::AnyObject
            | hir::TyKind::Array(_)
            | hir::TyKind::MatchArray(_)
            | hir::TyKind::MatchIndices(_)
            | hir::TyKind::Dict(_)
            | hir::TyKind::Interface(_)
            | hir::TyKind::Object(_)
            | hir::TyKind::Func(..) => true,
            hir::TyKind::Class(_) => !["__bigint", "__symbol"].into_iter().any(|p| {
                matches!(self.prelude_get(p).as_ref(),
                    Some(crate::Binding::Class(c)) if self.classes[*c].ty == m)
            }),
            _ => false,
        })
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
            ResolveState::Done => return,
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
        // Variables of the function a local class uses: hidden fields,
        // initialized first (see `localclass`).
        for name in self.capture_fields(&decl.captures, &fields) {
            fields.push(FieldInfo {
                name,
                ty: Ty::Undefined,
                readonly: true,
                access: ast::Access::Public,
                owner: idx,
                span: decl.name.span,
                init: None,
                param: None,
            });
        }
        let mut seen: HashMap<String, Span> = HashMap::default();
        let mut add_field = |this: &mut Self, f: FieldInfo, fields: &mut Vec<FieldInfo>| {
            // An inherited field declared again with its type (as tsc
            // allows): the inherited one.
            if !seen.contains_key(&f.name)
                && fields
                    .iter()
                    .any(|g| g.name == f.name && g.owner != idx && g.ty == f.ty && f.init.is_none())
            {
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

        // Constructor signature and parameter properties.
        let ctor_params: Vec<Ty> = match &decl.ctor {
            Some(c) => {
                let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
                let tys = self.param_types(&params);
                for (i, p) in c.params.iter().enumerate() {
                    if let Some((access, readonly)) = p.property {
                        add_field(
                            self,
                            FieldInfo {
                                name: p.param.name.name.clone(),
                                ty: tys[i],
                                readonly,
                                access,
                                owner: idx,
                                span: p.param.span,
                                init: None,
                                param: Some(i),
                            },
                            &mut fields,
                        );
                    }
                }
                tys
            }
            None => match parent {
                Some(p) => self.funcs[self.classes[p].ctor.0 as usize].params.clone(),
                None => Vec::new(),
            },
        };
        self.classes[idx].ctor_access = decl
            .ctor
            .as_ref()
            .map(|c| c.access)
            .unwrap_or_default_access();

        // Instance fields (initializers are checked later, see
        // `check_field_initializers`).
        for f in decl.fields.iter().filter(|f| !f.is_static) {
            let ty = match &f.ty {
                Some(t) => {
                    let t = self.resolve_type(t);
                    if f.optional {
                        Ty::union([t, Ty::Undefined])
                    } else {
                        t
                    }
                }
                None if f.init.is_some() => Ty::Error, // inferred below
                None => {
                    self.error(
                        codes::CANNOT_INFER,
                        format!(
                            "field `{}` needs a type annotation or an initializer",
                            f.name.name
                        ),
                        f.name.span,
                    );
                    Ty::Error
                }
            };
            add_field(
                self,
                FieldInfo {
                    name: f.name.name.clone(),
                    ty,
                    readonly: f.readonly,
                    access: f.access,
                    owner: idx,
                    span: f.name.span,
                    init: None,
                    param: None,
                },
                &mut fields,
            );
        }

        // Inherit parent static members (a subclass may override them with
        // its own static declarations of the same name).
        if let Some(p) = parent {
            let inherited = self.classes[p].statics.clone();
            self.classes[idx].statics.extend(inherited);
        }
        let mut own_statics: tsl_diagnostics::map::HashSet<String> =
            tsl_diagnostics::map::HashSet::default();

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

        // Static fields become module globals.
        self.resolve_static_fields(idx, decl, &mut own_statics);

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
        c.fields = fields;
        c.methods = methods;
        c.vtable = vtable;
        c.ctor = ctor;
        c.generic_methods = generic_methods;
        c.state = ResolveState::Done;

        // The instances of inherited generic methods that were already
        // given vtable slots.
        self.fill_inherited_generic_slots(idx, parent);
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
                    } else if args.is_empty() && !crate::all_defaulted(&self.classes[p].type_params)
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

    /// The members a class inherits from `parent`: its instance generic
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
            Some(p) => self.classes[p]
                .generic_methods
                .iter()
                .filter(|g| !g.is_static)
                .cloned()
                .collect(),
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

    /// Declares the methods of class `idx`: generic methods, static methods,
    /// and instance methods with their vtable slots.
    #[allow(clippy::too_many_arguments)]
    fn resolve_methods(
        &mut self,
        idx: usize,
        decl: &ast::ClassDecl,
        seen: &HashMap<String, Span>,
        own_statics: &mut tsl_diagnostics::map::HashSet<String>,
        generic_methods: &mut Vec<GenericMethod>,
        methods: &mut Vec<MethodInfo>,
        vtable: &mut Vec<FuncId>,
    ) {
        let mut method_names: HashMap<String, Span> = HashMap::default();
        for (mi, m) in decl.methods.iter().enumerate() {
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
                if methods.iter().any(|x| x.name == m.name.name) {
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
            let params = self.param_types(&m.params);
            let ret = if m.name.name.starts_with("set#") {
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
            self.register_sigs(func, sigs);
            self.funcs.push(FuncInfo {
                name: format!("{}.{}", self.classes[idx].name, m.name.name),
                source: if is_abstract {
                    FuncSource::Abstract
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
                self.classes[idx].statics.insert(
                    m.name.name.clone(),
                    StaticMember::Method {
                        func,
                        access: m.access,
                        owner: idx,
                    },
                );
                continue;
            }
            match methods.iter_mut().find(|x| x.name == m.name.name) {
                Some(existing) if self.override_changes_abi(existing.func, func) => {
                    // Another signature: a new slot for calls with this
                    // one, and in the old slot a thunk converting calls
                    // with the overridden signature.
                    let base = existing.func;
                    let slot = vtable.len() as u32;
                    vtable.push(func);
                    let thunk = self.declare_override_thunk(idx, base, func, slot, m.name.span);
                    vtable[existing.slot as usize] = thunk;
                    existing.slot = slot;
                    existing.func = func;
                    existing.owner = idx;
                    existing.access = m.access;
                    existing.is_abstract = is_abstract;
                }
                Some(existing) => {
                    // Override: same slot, new implementation.
                    vtable[existing.slot as usize] = func;
                    existing.func = func;
                    existing.owner = idx;
                    existing.access = m.access;
                    existing.is_abstract = is_abstract;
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
        own_statics: &mut tsl_diagnostics::map::HashSet<String>,
    ) {
        for f in decl.fields.iter().filter(|f| f.is_static) {
            let ty = f.ty.as_ref().map(|t| self.resolve_type(t));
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
        for m in methods.iter_mut() {
            if !m.is_abstract {
                continue;
            }
            if let Some(prop) = m.name.strip_prefix("get#") {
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
            } else if let Some(prop) = m.name.strip_prefix("set#") {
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

    /// Fills the slots of class `idx` for the instances of inherited generic
    /// methods that were already given vtable slots.
    fn fill_inherited_generic_slots(&mut self, idx: usize, parent: Option<usize>) {
        let mut a = parent;
        while let Some(p) = a {
            for (name, args, slot) in self.classes[p].generic_slots.clone() {
                self.fill_generic_slot(idx, &name, &args, slot);
            }
            for (name, given, slot) in self.classes[p].filler_slots.clone() {
                self.fill_filler_slot(idx, p, &name, given, slot);
            }
            a = self.classes[p].parent;
        }
    }

    /// The vtable slot of the fillers of method `name` for calls giving
    /// `given` arguments, for receivers of class `class` (allocated like
    /// the slots of generic methods).
    pub(crate) fn filler_slot(&mut self, class: usize, name: &str, given: usize) -> u32 {
        let has = |c: &ClassInfo| c.method(name).is_some();
        let mut root = class;
        while let Some(p) = self.classes[root].parent {
            if !has(&self.classes[p]) {
                break;
            }
            root = p;
        }
        if let Some(&(_, _, s)) = self.classes[root]
            .filler_slots
            .iter()
            .find(|(n, g, _)| n == name && *g == given)
        {
            return s;
        }
        let tree: Vec<usize> = (0..self.classes.len())
            .filter(|&d| self.classes[d].state == ResolveState::Done && self.is_subclass(d, root))
            .collect();
        let slot = tree
            .iter()
            .map(|&d| self.classes[d].vtable.len())
            .max()
            .unwrap_or(0) as u32;
        self.classes[root]
            .filler_slots
            .push((name.to_string(), given, slot));
        for d in tree {
            self.fill_filler_slot(d, root, name, given, slot);
        }
        slot
    }

    /// Puts class `class`'s filler of method `name` in vtable slot `slot`:
    /// it calls the class's implementation, with the default values of its
    /// declaration if it declares them (else those of the method of class
    /// `root`).
    fn fill_filler_slot(&mut self, class: usize, root: usize, name: &str, given: usize, slot: u32) {
        let Some(m) = self.classes[class].method(name).cloned() else {
            return;
        };
        let from = if self.fills(m.func, given) {
            m.func
        } else {
            match self.classes[root].method(name) {
                Some(r) => r.func,
                None => return,
            }
        };
        let f = self.default_filler(m.func, given, from);
        let vt = &mut self.classes[class].vtable;
        while vt.len() <= slot as usize {
            vt.push(f);
        }
        vt[slot as usize] = f;
    }

    /// Instantiates the generic method `mi` of class `owner` with type
    /// arguments `args`.
    pub(crate) fn instantiate_method(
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
        if let Some(&f) = self.method_instances.get(&(owner, mi, args.clone())) {
            return Some(f);
        }
        let owner_depth = self.class_inst_depth.get(&owner).copied().unwrap_or(0);
        let effective_depth = self.inst_depth.max(owner_depth);
        let prev_depth = std::mem::replace(&mut self.inst_depth, effective_depth);
        if !self.check_inst_depth(&m.name.name, span) {
            self.inst_depth = prev_depth;
            return None;
        }
        let owner_ns = self.class_ns(owner);
        let Some(env) = self.with_ns(owner_ns.clone(), |this| {
            this.with_type_env(&class_env, |this| {
                this.type_arguments(&m.type_params, &args, &m.name.name, span)
            })
        }) else {
            self.inst_depth = prev_depth;
            return None;
        };
        let mut full = class_env;
        full.extend(env);
        let next_depth = effective_depth + 1;
        self.inst_depth = next_depth;
        let (params, ret, pred) = self.with_ns(owner_ns, |this| {
            this.with_type_env(&full, |this| {
                let params = this.param_types(&m.params);
                let ret = m.ret.as_ref().map(|t| this.resolve_type(t));
                let pred = this.resolve_predicate(&m.params, m.ret.as_ref());
                (params, ret, pred)
            })
        });
        self.inst_depth = prev_depth;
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
                crate::generics::type_list(&args)
            ),
            source: if is_abstract {
                FuncSource::Abstract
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

    /// The vtable slot of the instance of generic method `name` with type
    /// arguments `args`, for receivers of class `class`: allocated in the
    /// whole hierarchy below the class declaring the method first, after
    /// every slot used there, and filled in every class of it.
    pub(crate) fn generic_slot(&mut self, class: usize, name: &str, args: &[Ty]) -> u32 {
        let has = |c: &ClassInfo| {
            c.generic_methods
                .iter()
                .any(|g| g.name == name && !g.is_static)
        };
        let mut root = class;
        while let Some(p) = self.classes[root].parent {
            if !has(&self.classes[p]) {
                break;
            }
            root = p;
        }
        if let Some(&(_, _, s)) = self.classes[root]
            .generic_slots
            .iter()
            .find(|(n, a, _)| n == name && a == args)
        {
            return s;
        }
        let tree: Vec<usize> = (0..self.classes.len())
            .filter(|&d| self.classes[d].state == ResolveState::Done && self.is_subclass(d, root))
            .collect();
        let slot = tree
            .iter()
            .map(|&d| self.classes[d].vtable.len())
            .max()
            .unwrap_or(0) as u32;
        self.classes[root]
            .generic_slots
            .push((name.to_string(), args.to_vec(), slot));
        for d in tree {
            self.fill_generic_slot(d, name, args, slot);
        }
        slot
    }

    /// Puts class `class`'s instance of generic method `name` in vtable
    /// slot `slot` (padding the vtable with it up to there).
    fn fill_generic_slot(&mut self, class: usize, name: &str, args: &[Ty], slot: u32) {
        let Some(g) = self.classes[class]
            .generic_methods
            .iter()
            .find(|g| g.name == name && !g.is_static)
            .cloned()
        else {
            return;
        };
        let span = self.class_decl(g.owner).methods[g.mi].name.span;
        let Some(f) = self.instantiate_method(g.owner, g.mi, args.to_vec(), span) else {
            return;
        };
        let vt = &mut self.classes[class].vtable;
        while vt.len() <= slot as usize {
            vt.push(f);
        }
        vt[slot as usize] = f;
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
    /// classes are resolved) and infers unannotated field types.
    pub(crate) fn check_field_initializers(&mut self) {
        for idx in 0..self.classes.len() {
            let c = &self.classes[idx];
            if c.anonymous || !c.type_params.is_empty() || c.template.is_some() {
                // Instances are checked when they are created.
                continue;
            }
            if self.has_capture_fields(idx) {
                // Checked at the class declaration (`bind_class_captures`).
                continue;
            }
            self.check_class_initializers(idx);
        }
        // Subclasses copied field types before inference; refresh them.
        for idx in 0..self.classes.len() {
            if let Some(p) = self.classes[idx].parent {
                let parent_tys: Vec<Ty> = self.classes[p].fields.iter().map(|f| f.ty).collect();
                for (i, t) in parent_tys.into_iter().enumerate() {
                    self.classes[idx].fields[i].ty = t;
                }
            }
        }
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
        {
            let decl = self.class_decl(idx);
            for f in decl.fields.iter().filter(|f| !f.is_static) {
                let Some(init) = &f.init else {
                    continue;
                };
                let Some((fi, info)) = self.classes[idx].field(&f.name.name) else {
                    continue;
                };
                if info.owner != idx {
                    continue;
                }
                let declared = info.ty;
                let mut ctx = self.method_ctx(Some(idx), Some(idx), RetMode::Known(Ty::Void));
                let e = if f.ty.is_some() {
                    self.check_expr_coerce(&mut ctx, init, declared)
                } else {
                    let e = self.check_expr(&mut ctx, init, None);
                    self.check_storable(&e, f.name.span);
                    self.classes[idx].fields[fi].ty = e.ty;
                    e
                };
                self.classes[idx].fields[fi].init = Some(e);
            }
        }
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
        if let Some(c) = &decl.ctor {
            let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
            ctx.boxed_names = crate::closure::boxed_names(&params, &c.body.stmts);
            ctx.closure_assigned = crate::closure::closure_assigned(&c.body.stmts);
            ctx.assigned_names = Some(crate::narrow::assigned_paths(&c.body.stmts).0);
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
        for (name, &ty) in param_names.iter().zip(&param_tys) {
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

        // Field setup: parameter properties, then initializers.
        let this = |ty: Ty| hir::Expr {
            kind: ExprKind::Load(Place::Local(hir::LocalId(0))),
            ty,
            span: decl.name.span,
        };
        let class_ty = self.classes[class].ty;
        let mut setup = Vec::new();
        for (fi, f) in self.classes[class].fields.iter().enumerate() {
            if f.owner != class {
                continue;
            }
            let value = match (f.param, &f.init) {
                (Some(pi), _) => hir::Expr {
                    kind: ExprKind::Load(Place::Local(params[pi + 1])),
                    ty: f.ty,
                    span: f.span,
                },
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
                ty: f.ty,
                span: f.span,
            }));
        }

        let mut body = Vec::new();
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
                let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
                self.param_patterns(&mut ctx, &params, &mut body);
                self.check_stmts(&mut ctx, &c.body.stmts, &mut body);
            }
            (Some(c), Some(_)) => {
                ctx.pending_setup = Some(setup);
                let params: Vec<ast::Param> = c.params.iter().map(|p| p.param.clone()).collect();
                self.param_patterns(&mut ctx, &params, &mut body);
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

        // Every own field must be initialized.
        let assigned = top_level_this_assignments(decl.ctor.as_ref());
        for f in &self.classes[class].fields {
            if f.owner == class
                && f.param.is_none()
                && f.init.is_none()
                && !f.ty.is_nullable()
                && !assigned.contains(&f.name)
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
        let same_decl = ctx
            .class_scope
            .is_some_and(|c| decl_of(c) == decl_of(owner));
        let ok = match access {
            Access::Public => true,
            Access::Private => same_decl,
            Access::Protected => {
                same_decl || ctx.class_scope.is_some_and(|c| self.is_subclass(c, owner))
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

    /// The function that objects of class `class` and of its subclasses
    /// all run for `slot`, when there is one: the implementation shared by
    /// every concrete class that can be the receiver (even when `class`
    /// declares the method abstract), or else the method of `class` itself
    /// when no subclass overrides it.
    fn sole_impl(&self, class: usize, slot: u32) -> Option<FuncId> {
        crate::prof("sole_impl", || self.sole_impl_(class, slot))
    }

    fn sole_impl_(&self, class: usize, slot: u32) -> Option<FuncId> {
        // (Itself, and the classes that extend one.)
        let classes = self.indexed_classes(|f| {
            let mut out = f.derived.clone();
            out.push(class);
            out
        });
        let mut found = None;
        for &k in &classes {
            let c = &self.classes[k];
            if c.state != ResolveState::Done
                || c.is_abstract
                || !c.type_params.is_empty()
                || !self.is_subclass(k, class)
            {
                continue;
            }
            let g = *c.vtable.get(slot as usize)?;
            match found {
                None => found = Some(g),
                Some(f) if f != g => return None,
                _ => {}
            }
        }
        if found.is_some() {
            return found;
        }
        // No concrete receiver yet: the method itself, unless abstract or
        // overridden.
        let f = self.classes[class].vtable[slot as usize];
        let overridden = classes.iter().any(|&k| {
            let c = &self.classes[k];
            c.state == ResolveState::Done
                && self.is_subclass(k, class)
                && c.vtable.get(slot as usize).is_some_and(|&g| g != f)
        });
        let is_abstract = self.classes[class]
            .methods
            .iter()
            .any(|m| m.slot == slot && m.is_abstract);
        (!overridden && !is_abstract).then_some(f)
    }

    /// Whether calls of `slot` on objects of class `class` must dispatch
    /// dynamically (objects of the class and its subclasses may run
    /// different functions for it).
    /// Whether method `func` overriding `base` takes or returns values
    /// another way, so calls made with `base`'s signature need converting:
    /// other parameter types or another number of parameters, or a
    /// return type that is not the same or a subclass (an inferred return
    /// type is taken as the same).
    fn override_changes_abi(&self, base: FuncId, func: FuncId) -> bool {
        let b = &self.funcs[base.0 as usize];
        let f = &self.funcs[func.0 as usize];
        if b.params != f.params {
            return true;
        }
        match (b.ret, f.ret) {
            (Some(br), Some(fr)) if br != fr => {
                match (self.class_index(br), self.class_index(fr)) {
                    (Some(bc), Some(fc)) => !self.is_subclass(fc, bc),
                    _ => true,
                }
            }
            _ => false,
        }
    }

    /// Declares the thunk taking calls of `base`'s signature to `func`
    /// (in vtable slot `slot` of class `class`); its body is built by
    /// [`Self::build_override_thunks`].
    fn declare_override_thunk(
        &mut self,
        class: usize,
        base: FuncId,
        func: FuncId,
        slot: u32,
        span: Span,
    ) -> FuncId {
        let id = FuncId(self.funcs.len() as u32);
        let b = &self.funcs[base.0 as usize];
        let name = format!("{}#override", self.funcs[func.0 as usize].name);
        let params = b.params.clone();
        let ret = b.ret;
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params,
            ret,
            hir: None,
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.override_thunks.push(OverrideThunk {
            thunk: id,
            class,
            base,
            func,
            slot,
            span,
        });
        id
    }

    /// Builds the bodies of the override thunks (after checking, when the
    /// inferred return types are known): each converts its arguments to
    /// the overriding method's parameter types (`undefined` for the
    /// optional parameters it adds), calls the method's slot, and converts
    /// the result back.
    pub(crate) fn build_override_thunks(&mut self) {
        let thunks = std::mem::take(&mut self.override_thunks);
        for t in thunks {
            self.build_override_thunk(&t);
        }
    }

    fn build_override_thunk(&mut self, t: &OverrideThunk) {
        let base_params = self.funcs[t.base.0 as usize].params.clone();
        let base_ret = self.funcs[t.base.0 as usize].ret.unwrap_or(Ty::Error);
        let params = self.funcs[t.func.0 as usize].params.clone();
        let ret = self.funcs[t.func.0 as usize].ret.unwrap_or(Ty::Error);
        let span = t.span;
        let mut locals = vec![hir::Local {
            name: "this".into(),
            ty: self.classes[t.class].ty,
            boxed: false,
        }];
        locals.extend(base_params.iter().enumerate().map(|(i, &ty)| hir::Local {
            name: format!("#p{i}"),
            ty,
            boxed: false,
        }));
        let mark = self.diags.len();
        let mut args = vec![mk(
            ExprKind::Load(Place::Local(hir::LocalId(0))),
            locals[0].ty,
            span,
        )];
        let mut ok = true;
        for (i, &ty) in params.iter().enumerate() {
            let arg = match base_params.get(i) {
                Some(&bt) => {
                    let load = mk(
                        ExprKind::Load(Place::Local(hir::LocalId(i as u32 + 1))),
                        bt,
                        span,
                    );
                    self.coerce(load, ty)
                }
                None if ty.is_nullable() => mk(ExprKind::Const(hir::Const::Undefined), ty, span),
                None => {
                    ok = false;
                    break;
                }
            };
            args.push(arg);
        }
        let call = mk(ExprKind::CallVirtual { slot: t.slot, args }, ret, span);
        let body = if !ok {
            Vec::new()
        } else if base_ret == Ty::Void {
            vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
        } else {
            let value = self.coerce(call, base_ret);
            vec![hir::Stmt::Return(Some(value))]
        };
        if !ok || self.diags.len() != mark {
            self.diags.truncate(mark);
            let base_name = self.funcs[t.base.0 as usize].name.clone();
            let name = self.funcs[t.func.0 as usize].name.clone();
            self.error(
                codes::TYPE_MISMATCH,
                format!("method `{name}` is not compatible with `{base_name}`, which it overrides"),
                span,
            );
        }
        let info = &mut self.funcs[t.thunk.0 as usize];
        info.ret = Some(base_ret);
        info.hir = Some(hir::Function {
            name: info.name.clone(),
            params: (0..locals.len() as u32).map(hir::LocalId).collect(),
            ret: base_ret,
            locals,
            body,
            span,
            captures: None,
        });
    }

    pub(crate) fn is_virtual(&self, class: usize, slot: u32) -> bool {
        self.sole_impl(class, slot).is_none()
    }

    /// The function a non-virtual call of `slot` on class `class` runs
    /// (`func` is the method found on `class`).
    pub(crate) fn direct_func(&self, class: usize, slot: u32, func: FuncId) -> FuncId {
        self.sole_impl(class, slot).unwrap_or(func)
    }

    /// The runtime kind of each prelude class that has one, by class index.
    fn prelude_class_kinds(&self) -> HashMap<usize, hir::ClassKind> {
        use hir::ClassKind as K;
        let named = [
            ("__bigint", K::BigInt),
            ("__symbol", K::Symbol),
            ("RegExp", K::RegExp),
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
        let decl = info.template.unwrap_or(c);
        prelude.get(&decl).copied().unwrap_or(hir::ClassKind::Plain)
    }

    pub(crate) fn finish_classes(&self) -> Vec<hir::Class> {
        let prelude = self.prelude_class_kinds();
        self.classes
            .iter()
            .enumerate()
            .map(|(i, c)| hir::Class {
                kind: self.class_kind(i, &prelude),
                name: c.name.clone(),
                ty: c.ty,
                parent: c.parent.map(|p| hir::ClassId(p as u32)),
                fields: c
                    .fields
                    .iter()
                    .map(|f| hir::Field {
                        name: f.name.clone(),
                        ty: f.ty,
                    })
                    .collect(),
                vtable: c.vtable.clone(),
                is_abstract: c.is_abstract,
            })
            .collect()
    }
}

trait DefaultAccess {
    fn unwrap_or_default_access(self) -> Access;
}

impl DefaultAccess for Option<Access> {
    fn unwrap_or_default_access(self) -> Access {
        self.unwrap_or(Access::Public)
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
