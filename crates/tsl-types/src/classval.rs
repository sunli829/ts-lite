//! Classes as values (C7e): `typeof C`, constructor types `new (...) => T`,
//! `new expr(args)`, `x instanceof expr`, and static members via class values.
//!
//! Each class used as a value gets a zero-field companion class `#class:<Name>`
//! and a singleton module global initialized at the start of `init`. Its
//! `#new` method constructs an instance, `#hasInstance` performs `instanceof`,
//! static fields are exposed via `get#x` / `set#x` reading/writing the class's
//! real globals (keeping `C.x` and `cls.x` live-shared), and static methods
//! forward directly to `C.m`. `typeof C` and `new (...) => T` are structural
//! interfaces so subclasses and compatible constructors work seamlessly
//! through the existing itable dispatch (and devirtualize when monomorphic).

use tsl_diagnostics::{codes, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, GlobalId, LocalId, Place, Ty};
use tsl_syntax::ast::{self, Access};

use crate::{
    accessor::{getter, setter},
    class::{ClassInfo, MethodInfo, ResolveState, StaticMember},
    expr::error_expr,
    iface::{CtorSig, IfaceInfo, Members},
    CheckState, Checker, FnCtx, FuncInfo, FuncSource, GlobalInfo, RetMode,
};

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

/// The user-facing class name without internal `#mK.` / `#localK.` / namespace
/// prefixes.
pub(crate) fn short_class_name(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

impl Checker<'_> {
    /// Whether `ty` is a constructor / class-value type (`typeof C`,
    /// `new (...) => T`, or an interface with a construct signature).
    pub(crate) fn is_ctor_type(&self, ty: Ty) -> bool {
        if let Some(i) = self.ifaces.iter().find(|i| i.ty == ty) {
            return i.members.ctor.is_some()
                || i.sigs
                    .iter()
                    .any(|s| matches!(s, ast::MemberSig::Ctor { .. }));
        }
        if let Some(c) = self.class_index(ty) {
            return self.classes[c].name.starts_with("#class:");
        }
        false
    }

    /// Construct signature of a constructor / class-value type, if any.
    pub(crate) fn ctor_sig_of(&mut self, ty: Ty) -> Option<CtorSig> {
        self.members_of(ty).and_then(|m| m.ctor)
    }

    /// Whether a constructor returning `have` satisfies a construct signature
    /// expecting `want` (covariant return type for reference / object types).
    pub(crate) fn covariant_ctor_ret(&mut self, have: Ty, want: Ty) -> bool {
        if have == want || have == Ty::Error || want == Ty::Error {
            return true;
        }
        if want.is_dynamic() {
            return true;
        }
        if self.upcasts_to(have, want) {
            return true;
        }
        if want.is_structural() && self.structural_mismatch(have, want) == Some(None) {
            return true;
        }
        if want.is_union()
            && want
                .members()
                .iter()
                .any(|&m| !m.is_nullish() && self.covariant_ctor_ret(have, m))
        {
            return true;
        }
        false
    }

    /// Interns a constructor type `[abstract] new (...params) => ret`.
    pub(crate) fn ctor_type(
        &mut self,
        params: Vec<Ty>,
        ret: Ty,
        rest: bool,
        is_abstract: bool,
    ) -> Ty {
        let key = (params.clone(), ret, rest, is_abstract);
        if let Some(&ty) = self.ctor_ifaces.get(&key) {
            return ty;
        }
        let mut display = String::new();
        if is_abstract {
            display.push_str("abstract ");
        }
        display.push_str("new (");
        for (i, p) in params.iter().enumerate() {
            if i > 0 {
                display.push_str(", ");
            }
            if rest && i + 1 == params.len() {
                display.push_str("...");
            }
            display.push_str(&p.to_string());
        }
        display.push_str(") => ");
        display.push_str(&ret.to_string());

        let ty = Ty::new_interface(&display);
        let mut methods = Vec::new();
        if !is_abstract {
            methods.push(("#new".to_string(), params.clone(), ret));
        }
        methods.push(("#hasInstance".to_string(), vec![Ty::Unknown], Ty::Bool));
        let members = Members {
            fields: Vec::new(),
            methods,
            rest_methods: Default::default(),
            generic: Vec::new(),
            ctor: Some(CtorSig {
                params,
                ret,
                rest,
                is_abstract,
            }),
        };
        self.ifaces.push(IfaceInfo {
            name: display,
            ty,
            sigs: Vec::new(),
            extends: Vec::new(),
            members,
            state: ResolveState::Done,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
        });
        self.ctor_ifaces.insert(key, ty);
        ty
    }

    /// Resolves `typeof C` for a class `class`.
    pub(crate) fn class_typeof(&mut self, class: usize, span: Span) -> Ty {
        if !self.classes[class].type_params.is_empty() {
            let tps = self.classes[class].type_params.clone();
            if crate::all_defaulted(&tps) {
                if let Some(inst) = self.instantiate_class(class, Vec::new(), span) {
                    return self.class_typeof(inst, span);
                }
                return Ty::Error;
            }
            let name = short_class_name(&self.classes[class].name).to_string();
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("using generic class `{name}` as a value requires explicit type arguments (e.g. `{name}<T>`)"),
                span,
            );
            return Ty::Error;
        }
        if let Some(&ty) = self.class_typeofs.get(&class) {
            return ty;
        }
        self.resolve_class(class);

        let short = short_class_name(&self.classes[class].name).to_string();
        let display = format!("typeof {short}");
        let ty = Ty::new_interface(&display);
        let iface_idx = self.ifaces.len();
        self.ifaces.push(IfaceInfo {
            name: display,
            ty,
            sigs: Vec::new(),
            extends: Vec::new(),
            members: Members::default(),
            state: ResolveState::InProgress,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_instances: Vec::new(),
        });
        self.class_typeofs.insert(class, ty);

        let ctor_id = self.classes[class].ctor;
        let ctor_params = self.funcs[ctor_id.0 as usize].params.clone();
        let ctor_rest = self.class_ctor_has_rest(class);
        let class_ty = self.classes[class].ty;
        let is_abstract = self.classes[class].is_abstract;

        let mut methods = Vec::new();
        if !is_abstract {
            methods.push(("#new".to_string(), ctor_params.clone(), class_ty));
        }
        methods.push(("#hasInstance".to_string(), vec![Ty::Unknown], Ty::Bool));

        let mut statics: Vec<(String, StaticMember)> = self.classes[class]
            .statics
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        statics.sort_by(|a, b| a.0.cmp(&b.0));

        let mut has_name = false;
        for (name, member) in statics {
            match member {
                StaticMember::Field {
                    global,
                    readonly,
                    access,
                    ..
                } => {
                    if access != Access::Public {
                        continue;
                    }
                    if name == "name" {
                        has_name = true;
                    }
                    let ft = self.static_field_ty(class, &name, global);
                    self.accessor_names.insert(name.clone());
                    methods.push((getter(&name), Vec::new(), ft));
                    if !readonly {
                        methods.push((setter(&name), vec![ft], Ty::Void));
                    }
                }
                StaticMember::Method { func, access, .. } => {
                    if access != Access::Public {
                        continue;
                    }
                    if name == "name" || name == "get#name" {
                        has_name = true;
                    }
                    if let Some(prop) = name
                        .strip_prefix("get#")
                        .or_else(|| name.strip_prefix("set#"))
                    {
                        self.accessor_names.insert(prop.to_string());
                    }
                    let params = self.funcs[func.0 as usize].params.clone();
                    let ret = self.method_ret(func, span);
                    methods.push((name, params, ret));
                }
            }
        }
        if !has_name {
            self.accessor_names.insert("name".to_string());
            methods.push((getter("name"), Vec::new(), Ty::Str));
        }

        self.ifaces[iface_idx].members = Members {
            fields: Vec::new(),
            methods,
            rest_methods: Default::default(),
            generic: Vec::new(),
            ctor: Some(CtorSig {
                params: ctor_params,
                ret: class_ty,
                rest: ctor_rest,
                is_abstract,
            }),
        };
        self.ifaces[iface_idx].state = ResolveState::Done;
        ty
    }

    /// Whether class `class`'s constructor (own or inherited) ends with a rest
    /// parameter.
    fn class_ctor_has_rest(&self, class: usize) -> bool {
        let mut cur = Some(class);
        while let Some(c) = cur {
            if self.classes[c].item != usize::MAX {
                if let Some(ctor) = &self.class_decl(c).ctor {
                    return ctor.params.last().is_some_and(|p| p.param.rest);
                }
            }
            cur = self.classes[c].parent;
        }
        false
    }

    /// Type of a static field `name` (with global `global`) of `class`,
    /// inferring from its initializer on demand if not yet checked.
    pub(crate) fn static_field_ty(&mut self, class: usize, name: &str, global: GlobalId) -> Ty {
        if let Some(ty) = self.globals[global.0 as usize].ty {
            return ty;
        }
        // Walk up to the declaring class to find the static field initializer.
        let mut cur = Some(class);
        let mut found = None;
        while let Some(c) = cur {
            if self.classes[c].item != usize::MAX {
                let decl = self.class_decl(c);
                if let Some(f) = decl
                    .fields
                    .iter()
                    .find(|f| f.is_static && f.name.name == name)
                {
                    if let Some(init) = &f.init {
                        found = Some((c, init.clone()));
                        break;
                    }
                }
            }
            cur = self.classes[c].parent;
        }
        let Some((owner, init)) = found else {
            return Ty::Error;
        };
        if !self.typeof_pending.insert(global) {
            return Ty::Error;
        }
        let before = self.diags.len();
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
        ctx.class_scope = Some(owner);
        let ns = self.class_ns(owner);
        let mut ty = Ty::Error;
        self.with_ns(ns, |this| {
            this.probe(&mut ctx, None, |this, ctx| {
                ty = this.check_expr(ctx, &init, None).ty;
            });
        });
        self.diags.truncate(before);
        self.typeof_pending.remove(&global);
        ty
    }

    /// Ensures the companion class `#class:<Name>` and singleton global for
    /// `class` exist; returns `(companion_class_idx, singleton_global_id)`.
    pub(crate) fn ensure_class_value(&mut self, class: usize, span: Span) -> (usize, GlobalId) {
        if let Some(&pair) = self.class_values.get(&class) {
            return pair;
        }
        let typeof_ty = self.class_typeof(class, span);
        let short = short_class_name(&self.classes[class].name).to_string();
        let comp_name = format!("#class:{short}");
        let comp_ty = Ty::new_class(&comp_name);
        let comp = self.classes.len();

        // Default empty constructor for the zero-field companion class.
        let comp_ctor = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: format!("{comp_name}.constructor"),
            source: FuncSource::Abstract,
            params: Vec::new(),
            ret: Some(Ty::Void),
            state: CheckState::Done,
            hir: Some(hir::Function {
                name: format!("{comp_name}.constructor"),
                params: vec![LocalId(0)],
                ret: Ty::Void,
                locals: vec![hir::Local {
                    name: "this".into(),
                    ty: comp_ty,
                    boxed: false,
                }],
                body: Vec::new(),
                span: Span::default(),
                captures: None,
            }),
            exported: false,
            this_class: Some(comp),
            class_scope: Some(comp),
            type_params: Vec::new(),
            type_args: Vec::new(),
        });

        let mut methods: Vec<MethodInfo> = Vec::new();
        let mut vtable: Vec<FuncId> = Vec::new();
        let add_method = |this: &mut Self,
                          methods: &mut Vec<MethodInfo>,
                          vtable: &mut Vec<FuncId>,
                          name: String,
                          params: Vec<Ty>,
                          ret: Ty,
                          body: Vec<hir::Stmt>| {
            let mut locals = vec![hir::Local {
                name: "this".into(),
                ty: comp_ty,
                boxed: false,
            }];
            let mut param_ids = vec![LocalId(0)];
            for (i, &pt) in params.iter().enumerate() {
                let id = LocalId((i + 1) as u32);
                locals.push(hir::Local {
                    name: format!("#p{i}"),
                    ty: pt,
                    boxed: false,
                });
                param_ids.push(id);
            }
            let func = FuncId(this.funcs.len() as u32);
            this.funcs.push(FuncInfo {
                name: format!("{comp_name}.{name}"),
                source: FuncSource::Abstract,
                params,
                ret: Some(ret),
                state: CheckState::Done,
                hir: Some(hir::Function {
                    name: format!("{comp_name}.{name}"),
                    params: param_ids,
                    ret,
                    locals,
                    body,
                    span: Span::default(),
                    captures: None,
                }),
                exported: false,
                this_class: Some(comp),
                class_scope: Some(comp),
                type_params: Vec::new(),
                type_args: Vec::new(),
            });
            let slot = vtable.len() as u32;
            vtable.push(func);
            methods.push(MethodInfo {
                name,
                func,
                slot,
                owner: comp,
                access: Access::Public,
                is_abstract: false,
            });
        };

        // `#new`: constructs an instance of `class` (only for concrete
        // classes).
        if !self.classes[class].is_abstract {
            let ctor_id = self.classes[class].ctor;
            let ctor_params = self.funcs[ctor_id.0 as usize].params.clone();
            let class_ty = self.classes[class].ty;
            let args: Vec<hir::Expr> = ctor_params
                .iter()
                .enumerate()
                .map(|(i, &pt)| {
                    mk(
                        ExprKind::Load(Place::Local(LocalId((i + 1) as u32))),
                        pt,
                        Span::default(),
                    )
                })
                .collect();
            let new_expr = mk(
                ExprKind::New {
                    class: hir::ClassId(class as u32),
                    ctor: ctor_id,
                    args,
                },
                class_ty,
                Span::default(),
            );
            add_method(
                self,
                &mut methods,
                &mut vtable,
                "#new".to_string(),
                ctor_params,
                class_ty,
                vec![hir::Stmt::Return(Some(new_expr))],
            );
        }

        // `#hasInstance(x: any): boolean`: `return x instanceof Class`.
        let inst_expr = mk(
            ExprKind::InstanceOf {
                expr: Box::new(mk(
                    ExprKind::Load(Place::Local(LocalId(1))),
                    Ty::Unknown,
                    Span::default(),
                )),
                class: hir::ClassId(class as u32),
            },
            Ty::Bool,
            Span::default(),
        );
        add_method(
            self,
            &mut methods,
            &mut vtable,
            "#hasInstance".to_string(),
            vec![Ty::Unknown],
            Ty::Bool,
            vec![hir::Stmt::Return(Some(inst_expr))],
        );

        // Public static fields (live getters/setters on the real globals) and
        // public static methods (forwarding calls).
        let mut statics: Vec<(String, StaticMember)> = self.classes[class]
            .statics
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        statics.sort_by(|a, b| a.0.cmp(&b.0));

        let mut has_name = false;
        for (name, member) in statics {
            match member {
                StaticMember::Field {
                    global,
                    readonly,
                    access,
                    ..
                } => {
                    if access != Access::Public {
                        continue;
                    }
                    if name == "name" {
                        has_name = true;
                    }
                    let ft = self.static_field_ty(class, &name, global);
                    let load = mk(ExprKind::Load(Place::Global(global)), ft, Span::default());
                    add_method(
                        self,
                        &mut methods,
                        &mut vtable,
                        getter(&name),
                        Vec::new(),
                        ft,
                        vec![hir::Stmt::Return(Some(load))],
                    );
                    if !readonly {
                        let assign = mk(
                            ExprKind::Assign {
                                place: Place::Global(global),
                                value: Box::new(mk(
                                    ExprKind::Load(Place::Local(LocalId(1))),
                                    ft,
                                    Span::default(),
                                )),
                            },
                            ft,
                            Span::default(),
                        );
                        add_method(
                            self,
                            &mut methods,
                            &mut vtable,
                            setter(&name),
                            vec![ft],
                            Ty::Void,
                            vec![hir::Stmt::Expr(assign)],
                        );
                    }
                }
                StaticMember::Method { func, access, .. } => {
                    if access != Access::Public {
                        continue;
                    }
                    if name == "name" || name == "get#name" {
                        has_name = true;
                    }
                    let params = self.funcs[func.0 as usize].params.clone();
                    let ret = self.method_ret(func, span);
                    let call_args: Vec<hir::Expr> = params
                        .iter()
                        .enumerate()
                        .map(|(i, &pt)| {
                            mk(
                                ExprKind::Load(Place::Local(LocalId((i + 1) as u32))),
                                pt,
                                Span::default(),
                            )
                        })
                        .collect();
                    let call = mk(
                        ExprKind::Call {
                            func,
                            args: call_args,
                        },
                        ret,
                        Span::default(),
                    );
                    let body = if ret == Ty::Void {
                        vec![hir::Stmt::Expr(call)]
                    } else {
                        vec![hir::Stmt::Return(Some(call))]
                    };
                    add_method(self, &mut methods, &mut vtable, name, params, ret, body);
                }
            }
        }
        if !has_name {
            let name_lit = mk(
                ExprKind::Const(hir::Const::Str(short)),
                Ty::Str,
                Span::default(),
            );
            add_method(
                self,
                &mut methods,
                &mut vtable,
                getter("name"),
                Vec::new(),
                Ty::Str,
                vec![hir::Stmt::Return(Some(name_lit))],
            );
        }

        self.classes.push(ClassInfo {
            name: comp_name.clone(),
            ty: comp_ty,
            item: usize::MAX,
            parent: None,
            fields: Vec::new(),
            methods,
            vtable,
            statics: std::collections::HashMap::new(),
            ctor: comp_ctor,
            ctor_access: Access::Public,
            is_abstract: false,
            state: ResolveState::Done,
            anonymous: true,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template: None,
            generic_methods: Vec::new(),
            generic_slots: Vec::new(),
            filler_slots: Vec::new(),
            operators: Vec::new(),
        });

        let global = GlobalId(self.globals.len() as u32);
        self.globals.push(GlobalInfo {
            name: format!("#cls#{class}"),
            ty: Some(typeof_ty),
            span: Span::default(),
            maybe_unset: false,
        });
        self.class_values.insert(class, (comp, global));
        (comp, global)
    }

    /// Evaluates class `class` in value position (e.g. `const C = MyClass;`).
    pub(crate) fn class_as_value(&mut self, class: usize, span: Span) -> hir::Expr {
        if !self.classes[class].type_params.is_empty() {
            let tps = self.classes[class].type_params.clone();
            if crate::all_defaulted(&tps) {
                return match self.instantiate_class(class, Vec::new(), span) {
                    Some(inst) => self.class_as_value(inst, span),
                    None => error_expr(span),
                };
            }
            let name = short_class_name(&self.classes[class].name).to_string();
            self.error(
                codes::NOT_IMPLEMENTED,
                format!("using generic class `{name}` as a value requires explicit type arguments (e.g. `{name}<T>`)"),
                span,
            );
            return error_expr(span);
        }
        let typeof_ty = self.class_typeof(class, span);
        let (_, global) = self.ensure_class_value(class, span);
        mk(ExprKind::Load(Place::Global(global)), typeof_ty, span)
    }

    /// `new expr(args)` where `expr` is a value of constructor type.
    pub(crate) fn new_from_value(
        &mut self,
        ctx: &mut FnCtx,
        callee_expr: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if let Some(t) = type_args.first() {
            self.error(
                codes::NOT_IMPLEMENTED,
                "type arguments on a dynamic `new` expression are not supported",
                t.span(),
            );
        }
        let callee = self.check_expr(ctx, callee_expr, None);
        if callee.ty == Ty::Error {
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        }
        let (dispatch_ty, ctor) = if let Some(c) = self.ctor_sig_of(callee.ty) {
            (callee.ty, c)
        } else if callee.ty.is_union() {
            // A union of constructor types (e.g. `pickDog ? Dog : Cat`):
            // constructible when every member is a constructor with matching
            // parameter types.
            let members = callee.ty.members();
            let mut sigs = Vec::with_capacity(members.len());
            for m in members {
                if let Some(c) = self.ctor_sig_of(m) {
                    sigs.push(c);
                } else {
                    sigs.clear();
                    break;
                }
            }
            if !sigs.is_empty()
                && sigs
                    .iter()
                    .all(|s| s.params == sigs[0].params && s.rest == sigs[0].rest)
            {
                let is_abstract = sigs.iter().any(|s| s.is_abstract);
                let rets: Vec<Ty> = sigs.iter().map(|s| s.ret).collect();
                let ret = self.common_ctor_ret(&rets);
                let params = sigs[0].params.clone();
                let rest = sigs[0].rest;
                let common = self.ctor_type(params.clone(), ret, rest, is_abstract);
                (
                    common,
                    CtorSig {
                        params,
                        ret,
                        rest,
                        is_abstract,
                    },
                )
            } else {
                self.error(
                    codes::NOT_CALLABLE,
                    format!("`{}` is not constructible with `new`", callee.ty),
                    callee_expr.span,
                );
                for a in args {
                    self.check_expr(ctx, a, None);
                }
                return error_expr(span);
            }
        } else {
            self.error(
                codes::NOT_CALLABLE,
                format!("`{}` is not constructible with `new`", callee.ty),
                callee_expr.span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        };
        if ctor.is_abstract {
            self.error(
                codes::ABSTRACT,
                format!("cannot create an instance of abstract type `{}`", callee.ty),
                span,
            );
            for a in args {
                self.check_expr(ctx, a, None);
            }
            return error_expr(span);
        }
        let Some(members) = self.members_of(dispatch_ty) else {
            return error_expr(span);
        };
        let Some(method_idx) = members.methods.iter().position(|m| m.0 == "#new") else {
            return error_expr(span);
        };
        let checked_args = if ctor.rest {
            self.check_rest_args(ctx, "constructor", &ctor.params, args, span)
        } else {
            self.check_args(ctx, "constructor", &ctor.params, args, span)
        };
        let iface = self.iface_id(dispatch_ty);
        let mut all = vec![callee];
        all.extend(checked_args);
        mk(
            ExprKind::CallIface {
                iface,
                method: method_idx as u32,
                args: all,
            },
            ctor.ret,
            span,
        )
    }

    /// Common return type for a union of constructor signatures: the lowest
    /// common base class when all returns are subclasses of a shared class,
    /// otherwise their union.
    fn common_ctor_ret(&self, rets: &[Ty]) -> Ty {
        if rets.iter().all(|&r| r == rets[0]) {
            return rets[0];
        }
        let classes: Option<Vec<usize>> = rets.iter().map(|&r| self.class_index(r)).collect();
        if let Some(classes) = classes {
            let mut ancestors = Vec::new();
            let mut cur = Some(classes[0]);
            while let Some(c) = cur {
                ancestors.push(c);
                cur = self.classes[c].parent;
            }
            for a in ancestors {
                if classes.iter().all(|&c| self.is_subclass(c, a)) {
                    return self.classes[a].ty;
                }
            }
        }
        Ty::union(rets.iter().copied())
    }

    /// Checks `args` against a signature whose last parameter is a rest array.
    fn check_rest_args(
        &mut self,
        ctx: &mut FnCtx,
        name: &str,
        params: &[Ty],
        args: &[ast::Expr],
        span: Span,
    ) -> Vec<hir::Expr> {
        let fixed = params.len() - 1;
        let rest_ty = params[fixed];
        let elem = rest_ty.elem().unwrap_or(Ty::Error);
        if args.len() < fixed {
            return self.check_args(ctx, name, params, args, span);
        }
        let mut out = Vec::with_capacity(params.len());
        for (a, &p) in args[..fixed].iter().zip(&params[..fixed]) {
            out.push(self.check_expr_coerce(ctx, a, p));
        }
        let rest_expr = self.rest_array(ctx, &args[fixed..], elem, span);
        out.push(rest_expr);
        out
    }

    /// `lhs instanceof rhs` where `rhs` is a value of constructor type.
    pub(crate) fn instanceof_value(
        &mut self,
        ctx: &mut FnCtx,
        lhs: hir::Expr,
        rhs_expr: &ast::Expr,
        span: Span,
    ) -> hir::Expr {
        let rhs = self.check_expr(ctx, rhs_expr, None);
        if lhs.ty == Ty::Error || rhs.ty == Ty::Error {
            return error_expr(span);
        }
        if lhs.ty == Ty::Never {
            return hir::Expr {
                kind: hir::ExprKind::Const(hir::Const::Bool(false)),
                ty: Ty::Bool,
                span,
            };
        }
        if !lhs.ty.is_reference() || lhs.ty == Ty::Str {
            self.error(
                codes::TYPE_MISMATCH,
                format!("`instanceof` needs an object, found `{}`", lhs.ty),
                lhs.span,
            );
            return error_expr(span);
        }
        let Some(members) = self.members_of(rhs.ty) else {
            self.error(
                codes::NOT_A_CLASS,
                format!("`{}` is not a class constructor", rhs.ty),
                rhs_expr.span,
            );
            return error_expr(span);
        };
        let Some(method_idx) = members.methods.iter().position(|m| m.0 == "#hasInstance") else {
            self.error(
                codes::NOT_A_CLASS,
                format!("`{}` is not a class constructor", rhs.ty),
                rhs_expr.span,
            );
            return error_expr(span);
        };
        let iface = self.iface_id(rhs.ty);
        let lhs_any = self.coerce(lhs, Ty::Unknown);
        mk(
            ExprKind::CallIface {
                iface,
                method: method_idx as u32,
                args: vec![rhs, lhs_any],
            },
            Ty::Bool,
            span,
        )
    }

    /// Prepends singleton initializations (`#cls#c = new #class:C()`) and
    /// instantiated generic class static field initializations to the start of
    /// `init` so class values and generic static fields are always ready before
    /// any user code.
    pub(crate) fn prepend_class_value_inits(&mut self) {
        let mut stmts = Vec::new();
        // Initialize static fields of instantiated generic classes.
        let generic_insts: Vec<usize> = (0..self.classes.len())
            .filter(|&i| {
                self.class_values.contains_key(&i)
                    && self.classes[i].template.is_some()
                    && !self.classes[i].statics.is_empty()
                    && self.classes[i].item != usize::MAX
            })
            .collect();
        if !generic_insts.is_empty() {
            let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
            for i in generic_insts {
                let decl = self.class_decl(i).clone();
                let ns = self.class_ns(i);
                self.with_ns(ns, |this| {
                    this.init_statics_for(&mut ctx, i, &decl, &mut stmts);
                });
            }
            if !ctx.locals.is_empty() {
                if let Some(init) = &mut self.init {
                    init.locals.extend(ctx.locals);
                }
            }
        }
        if !self.class_values.is_empty() {
            let mut pairs: Vec<(usize, (usize, GlobalId))> =
                self.class_values.iter().map(|(&c, &v)| (c, v)).collect();
            pairs.sort_by_key(|(c, _)| *c);
            for (_, (comp, global)) in pairs {
                let ctor = self.classes[comp].ctor;
                let ty = self.globals[global.0 as usize].ty.unwrap_or(Ty::Error);
                let new_obj = mk(
                    ExprKind::New {
                        class: hir::ClassId(comp as u32),
                        ctor,
                        args: Vec::new(),
                    },
                    ty,
                    Span::default(),
                );
                stmts.push(hir::Stmt::Expr(mk(
                    ExprKind::Assign {
                        place: Place::Global(global),
                        value: Box::new(new_obj),
                    },
                    ty,
                    Span::default(),
                )));
            }
        }
        if !stmts.is_empty() {
            if let Some(init) = &mut self.init {
                stmts.append(&mut init.body);
                init.body = stmts;
            }
        }
    }

    /// Turns a dotted name `"a.b.c"` back into a member-access expression.
    pub(crate) fn dotted_to_expr(name: &ast::Ident) -> ast::Expr {
        let mut parts = name.name.split('.');
        let first = parts.next().unwrap_or(&name.name);
        let mut expr = ast::Expr {
            kind: ast::ExprKind::Ident(ast::Ident {
                name: first.to_string(),
                span: name.span,
            }),
            span: name.span,
        };
        for p in parts {
            expr = ast::Expr {
                kind: ast::ExprKind::Member {
                    object: Box::new(expr),
                    property: ast::Ident {
                        name: p.to_string(),
                        span: name.span,
                    },
                    optional: false,
                },
                span: name.span,
            };
        }
        expr
    }
}
