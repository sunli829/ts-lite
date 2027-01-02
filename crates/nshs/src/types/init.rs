//! What a module declares, and its top-level code.

use super::{
    class, closure, evolve, generator, hir_build::mk, hirwalk, layout::object_literal_init, narrow,
    synth::SynthFunc, typeops::has_typeof, Binding, CheckState, Checker, FnCtx, FuncInfo,
    FuncSource, GlobalInfo, RetMode,
};
use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::LOCAL_NS,
        Diagnostic, Span,
    },
    hir,
    hir::{ExprKind, FuncId, GlobalId, HostFnId, Ty},
    syntax::ast,
};

impl<'a> Checker<'a> {
    /// Declares hosts, functions and module-level variables.
    pub(super) fn collect(&mut self) {
        for (i, h) in self.hosts.iter().enumerate() {
            if h.module.is_none() {
                let id = HostFnId(i as u32);
                match h.kind {
                    hir::HostKind::Function | hir::HostKind::AsyncFunction => {
                        self.module_scope.insert(h.name.clone(), Binding::Host(id));
                    }
                    hir::HostKind::Class => {
                        self.module_scope
                            .insert(h.name.clone(), Binding::HostClass(id));
                    }
                    _ => {}
                }
            }
        }
        let module = self.module;
        self.pre_scan_accessors(module);
        for (i, ns) in module.namespaces.iter().enumerate() {
            // A namespace has the span of its first member (so that the
            // prelude's namespaces count as the prelude's).
            let name = ast::Ident {
                name: ns.clone(),
                span: self.first_ns_member_span(ns).unwrap_or_default(),
            };
            self.declare_module_name(&name, Binding::Namespace(i));
        }
        for (index, item) in module.items.iter().enumerate() {
            match item {
                ast::Item::Import(d) => self.declare_import(d),
                ast::Item::Export(d) => self.declare_export(d),
                ast::Item::Class(c) => self.declare_class(index, c),
                ast::Item::Interface(d) => self.declare_interface(d),
                ast::Item::TypeAlias { name, .. } => {
                    self.declare_module_name(name, Binding::Alias(index))
                }
                ast::Item::Enum(d) => {
                    let ns = self.decl_ns(&d.name.name, Some(d.name.span));
                    self.with_ns(ns, |this| this.declare_enum(d))
                }
                _ => {}
            }
        }
        self.link_modules(false);
        let mut annotated: Vec<(GlobalId, usize, &ast::TypeExpr)> = Vec::new();
        let mut hinted: Vec<(GlobalId, String)> = Vec::new();
        for (index, item) in module.items.iter().enumerate() {
            self.ns = self.item_ns(index);
            match item {
                ast::Item::Function(f) if !f.type_params.is_empty() => {
                    let id = FuncId(self.funcs.len() as u32);
                    self.funcs.push(FuncInfo {
                        name: f.name.name.clone(),
                        source: FuncSource::Function(index),
                        params: Vec::new(),
                        ret: None,
                        // Templates are never checked themselves.
                        state: CheckState::Done,
                        hir: None,
                        exported: false,
                        this_class: None,
                        class_scope: None,
                        type_params: f.type_params.clone(),
                        type_args: Vec::new(),
                    });
                    if f.proto.is_some() {
                        self.declare_proto(f, id);
                    } else {
                        self.declare_module_name(&f.name, Binding::Func(id));
                    }
                }
                ast::Item::Function(f) => {
                    self.typeof_waits = Some(Vec::new());
                    let mark = self.diags.len();
                    let params = self.param_list_types(&f.params);
                    let ret = f.ret.as_ref().map(|t| self.resolve_type(t));
                    let sigs =
                        self.pending_sigs(&f.params, f.ret.as_ref(), &f.overloads, Vec::new());
                    let id = FuncId(self.funcs.len() as u32);
                    let waits = self.typeof_waits.take().unwrap_or_default();
                    if !waits.is_empty() || std::mem::take(&mut self.typeof_later) {
                        // (Reported when resolved again.)
                        self.diags.truncate(mark);
                        let ready = self.late_sig_ready(&waits);
                        self.late_sigs.push((id, index, ready));
                    }
                    self.register_sigs(id, sigs);
                    self.funcs.push(FuncInfo {
                        name: f.name.name.clone(),
                        source: FuncSource::Function(index),
                        params,
                        ret,
                        state: CheckState::Pending,
                        hir: None,
                        exported: f.exported,
                        this_class: None,
                        class_scope: None,
                        type_params: Vec::new(),
                        type_args: Vec::new(),
                    });
                    if f.proto.is_some() {
                        self.declare_proto(f, id);
                    } else {
                        self.declare_module_name(&f.name, Binding::Func(id));
                    }
                }
                ast::Item::Class(_)
                | ast::Item::Interface(_)
                | ast::Item::TypeAlias { .. }
                | ast::Item::Enum(_)
                | ast::Item::Import(_)
                | ast::Item::Export(_) => {}
                ast::Item::Stmt(ast::Stmt {
                    kind:
                        ast::StmtKind::Let {
                            kind,
                            name,
                            ty,
                            init,
                        },
                    span,
                }) => {
                    // (Declared types are resolved once every declaration
                    // is known: `typeof` may name a later one.)
                    let id = GlobalId(self.globals.len() as u32);
                    if let Some(t) = ty {
                        annotated.push((id, index, t));
                    }
                    let ty = None;
                    if *kind == ast::LetKind::Const {
                        if let Some(ast::Expr {
                            kind: ast::ExprKind::Lambda(lam),
                            ..
                        }) = init
                        {
                            if let Some(pred) =
                                self.resolve_predicate(&lam.params, lam.ret.as_ref())
                            {
                                self.global_predicates.insert(id, pred);
                            }
                        }
                    }
                    self.let_globals.insert(index, id);
                    if *kind == ast::LetKind::Var {
                        self.var_globals.insert(id);
                    }
                    if *kind == ast::LetKind::Const {
                        self.constants.insert(id);
                    }
                    if *kind == ast::LetKind::Const
                        && ty.is_none()
                        && init.as_ref().and_then(object_literal_init).is_some()
                    {
                        self.literal_globals.insert(id, *span);
                        self.note_literal_spreads(*span, init.as_ref());
                        if let Some(name) = self.layout_hints.get(span).cloned() {
                            hinted.push((id, name));
                        }
                    }
                    if let Some(f) = init.as_ref().and_then(crate::syntax::expando::declared) {
                        let ns = name.name.rfind('.').map_or("", |i| &name.name[..=i]);
                        self.expando_fns.insert(id, format!("{ns}{f}"));
                    }
                    self.globals.push(GlobalInfo {
                        name: name.name.clone(),
                        ty,
                        span: *span,
                        maybe_unset: false,
                    });
                    self.declare_module_name(
                        name,
                        Binding::Global {
                            id,
                            mutable: *kind != ast::LetKind::Const,
                        },
                    );
                }
                // `const [a, b] = t;`: module variables `a` and `b`.
                ast::Item::Stmt(ast::Stmt {
                    kind:
                        ast::StmtKind::LetPattern {
                            kind: ast::LetKind::Const,
                            pattern,
                            ..
                        },
                    span,
                }) => {
                    let mut names = Vec::new();
                    generator::pattern_names(pattern, &mut names);
                    let ns = self.declared_in.stmts.get(&index);
                    let ns = ns.cloned().unwrap_or_default();
                    let mut globals = Vec::new();
                    for n in names {
                        let id = GlobalId(self.globals.len() as u32);
                        self.globals.push(GlobalInfo {
                            name: n.name.clone(),
                            ty: None,
                            span: *span,
                            maybe_unset: false,
                        });
                        let qualified = ast::Ident {
                            name: if ns.is_empty() {
                                n.name.clone()
                            } else {
                                format!("{ns}.{}", n.name)
                            },
                            span: n.span,
                        };
                        self.declare_module_name(
                            &qualified,
                            Binding::Global { id, mutable: false },
                        );
                        globals.push((n.name.clone(), id));
                    }
                    self.pattern_globals.insert(index, globals);
                }
                ast::Item::Stmt(_) => {}
            }
        }
        self.ns = String::new();
        for (q, item) in std::mem::take(&mut self.native_imports) {
            let id = self
                .funcs
                .iter()
                .position(|f| matches!(f.source, FuncSource::Function(i) if i == item))
                .expect("declared native function");
            self.declare_module_name(&q, Binding::Func(FuncId(id as u32)));
        }
        self.link_modules(true);
        self.name_generics_again();
        for (id, name) in hinted {
            if let Some(t) = self.resolve_layout_name(&name) {
                self.globals[id.0 as usize].ty = Some(t);
            }
        }
        for (id, index, t) in annotated {
            if self.globals[id.0 as usize].ty.is_none() {
                self.ns = self.item_ns(index);
                let ty = self.resolve_type(t);
                self.globals[id.0 as usize].ty = Some(ty);
            }
        }
        self.ns = String::new();
        self.check_ns_merge_clashes();
        for c in 0..self.classes.len() {
            self.resolve_class(c);
            let ns = self.class_ns(c);
            self.with_ns(ns, |this| this.resolve_template_statics(c));
        }
        for i in 0..self.ifaces.len() {
            self.resolve_interface(i);
        }
        for (index, item) in module.items.iter().enumerate() {
            if let ast::Item::TypeAlias {
                name,
                type_params,
                ty,
                ..
            } = item
            {
                // (`typeof x` of a function's variable: see
                // `note_local_type`.)
                let in_function = name.name.contains(LOCAL_NS) && has_typeof(ty);
                if type_params.is_empty() && !in_function {
                    self.resolve_alias(name, index);
                }
            }
        }
    }

    /// `const g = f;` of a module for a generic function `f`: `g` is
    /// another name of it, generic as `f` is (it has no one value).
    fn name_generics_again(&mut self) {
        let module = self.module;
        let ns = std::mem::take(&mut self.ns);
        for (index, item) in module.items.iter().enumerate() {
            let ast::Item::Stmt(ast::Stmt { kind, .. }) = item else {
                continue;
            };
            let ast::StmtKind::Let {
                kind: ast::LetKind::Const,
                ty: None,
                init: Some(init),
                ..
            } = kind
            else {
                continue;
            };
            let ast::ExprKind::Ident(of) = &init.kind else {
                continue;
            };
            self.ns = self.item_ns(index);
            let f = match self.module_get(&of.name) {
                Some(f @ Binding::Func(id))
                    if !self.funcs[id.0 as usize].type_params.is_empty() =>
                {
                    Some(f)
                }
                _ => None,
            };
            let (Some(f), Some(&id)) = (f, self.let_globals.get(&index)) else {
                continue;
            };
            let named = |b: &&mut Binding| matches!(b, Binding::Global { id: g, .. } if *g == id);
            let scopes = (self.module_scope.values_mut()).chain(self.module_exports.values_mut());
            scopes.filter(named).for_each(|b| *b = f);
            self.renamed_generics.insert(index);
        }
        self.ns = ns;
    }

    /// The type of a parameter with a type annotation (`T | null` for an
    /// optional parameter `x?: T`).
    pub(crate) fn param_type_of(&mut self, p: &ast::Param, t: &ast::TypeExpr) -> Ty {
        let ty = self.resolve_type(t);
        if p.rest && ty == Ty::Any {
            // (`...args: any`: whatever is given.)
            Ty::array(Ty::Any)
        } else if p.optional && ty != Ty::Error {
            Ty::union([ty, Ty::Undefined])
        } else {
            ty
        }
    }

    pub(crate) fn implicit_any(&mut self, p: &ast::Param) {
        // (An argument of a call of an error value: reported there.)
        if self.error_args > 0 {
            return;
        }
        self.diags.push(
            Diagnostic::error(
                codes::IMPLICIT_ANY,
                format!("parameter `{}` needs a type annotation", p.name.name),
            )
            .with_span(p.span)
            .with_help("implicit `any` is not supported; write the type"),
        );
    }

    /// Checks the module's top-level statements as the init function.
    pub(super) fn check_init(&mut self) {
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
        let module = self.module;
        let top: Vec<ast::Stmt> = module
            .items
            .iter()
            .filter_map(|i| match i {
                ast::Item::Stmt(s) => Some(s.clone()),
                _ => None,
            })
            .collect();
        let top = ast::Stmts::from(top);
        ctx.boxed_names = closure::boxed_names(&[], &top);
        // (Module variables functions of the module assign, too: not
        // narrowed by their initializers, as in TypeScript.)
        let functions = module.items.iter().filter_map(|i| match i {
            ast::Item::Function(f) => Some(f),
            _ => None,
        });
        ctx.assigned = closure::closure_assigned_by(&top, functions);
        // Top-level `await` makes the module a state machine (see
        // `generator`).
        self.begin_resumable(
            &mut ctx,
            generator::Mode::Async,
            Ty::Undefined,
            Ty::Undefined,
            Ty::Error,
        );
        let mut body = Vec::new();
        match self.link {
            Some(_) => self.init_files(&mut ctx, &mut body),
            None if !module.lazy_modules.is_empty() => self.init_modules(&mut ctx, &mut body),
            None => self.init_range(&mut ctx, 0, module.items.len(), &mut body),
        }
        self.resolve_late_sigs(usize::MAX);
        self.ns = String::new();
        let mut f = hir::Function {
            name: "<module>".to_string(),
            params: Vec::new(),
            ret: Ty::Void,
            locals: Vec::new(),
            body,
            span: Span::default(),
            captures: None,
        };
        if f.body.iter().any(hirwalk::stmt_suspends) && !self.has_errors_since(0) {
            // (The prelude's constants are made before anything waits: the
            // calls making them are the start function's, see `reach`.)
            let constant = |s: &hir::Stmt| {
                let hir::Stmt::Expr(e) = s else { return false };
                matches!(e.kind, ExprKind::Call { func, .. } if self.is_constant_init(func))
            };
            let (constants, rest) = f.body.into_iter().partition(constant);
            f.body = rest;
            if let Some(outer) = self.end_resumable(&mut ctx, Ty::Undefined, f.clone()) {
                f = outer;
            }
            f.body.splice(0..0, constants as Vec<hir::Stmt>);
        }
        if f.locals.is_empty() {
            f.locals = ctx.locals;
        }
        self.init = Some(f);
    }

    /// The type of the functions that run modules
    /// ([`Checker::lazy_runs`]): `() => Promise<undefined> | undefined`.
    fn module_run_result(&mut self) -> Ty {
        let promise = self.promise_of(Ty::Undefined, Span::default());
        Ty::union([promise, Ty::Undefined])
    }

    /// Declares [`Checker::lazy_runs`]. (Not in a program others go on
    /// from, all of whose modules run at the start: a new version of one
    /// takes its place then.)
    pub(super) fn declare_lazy_runs(&mut self) {
        if self.link.is_some() {
            return;
        }
        let module = self.module;
        for ns in module.lazy_modules.iter().flat_map(|(_, runs)| runs) {
            if self.lazy_runs.contains_key(ns) {
                continue;
            }
            let ret = Some(self.module_run_result());
            let func = self.push_synth_func(SynthFunc {
                name: format!("<module {ns}>"),
                params: Vec::new(),
                ret,
                hir: None,
                this_class: None,
                class_scope: None,
            });
            self.lazy_runs.insert(ns.clone(), func);
        }
    }

    /// The functions that run what the hidden import `import` of an
    /// `import()` names, in order: none for a module run at the start.
    pub(crate) fn module_runs(&mut self, import: &str, span: Span) -> hir::Expr {
        let module = self.module;
        let ns = match self.module_get(import) {
            Some(Binding::Namespace(i)) => module.namespaces[i].as_str(),
            _ => "",
        };
        let lazy = module.lazy_modules.iter().find(|(n, _)| n == ns);
        let mut runs = Vec::new();
        for ns in lazy.map_or(&[][..], |(_, runs)| runs) {
            if let Some(&f) = self.lazy_runs.get(ns) {
                runs.push(self.function_value(Binding::Func(f), span));
            }
        }
        let run = Ty::func(Vec::new(), self.module_run_result());
        mk(ExprKind::ArrayLit(runs), Ty::array(run), span)
    }

    /// Checks the module's items as [`Checker::init_range`] does: the code
    /// of the modules only `import()` reaches into functions of their own
    /// ([`Checker::lazy_runs`]), that of the others in the order they run.
    fn init_modules(&mut self, ctx: &mut FnCtx, body: &mut Vec<hir::Stmt>) {
        let module = self.module;
        let n = module.items.len();
        let mut parts: Vec<(usize, Vec<hir::Stmt>)> = Vec::new();
        let mut start = 0;
        while start < n {
            let Some(first) = (start..n).find(|&i| self.running_file(i).is_some()) else {
                self.init_range(ctx, start, n, body);
                break;
            };
            let file = self.running_file(first);
            let other = |i: &usize| self.running_file(*i).is_some_and(|f| Some(f) != file);
            let end = (start..n).find(other).unwrap_or(n);
            let ns = self.item_ns(first);
            let ns = ns.split('.').next().unwrap_or_default();
            if let Some(&func) = self.lazy_runs.get(ns) {
                self.init_lazy_module(ctx, func, start..end);
            } else {
                let global = (module.global_files.iter().zip(&module.globals_after))
                    .find(|(f, _)| Some(**f) == file);
                let place = match (module.run_order.iter().position(|m| m == ns), global) {
                    (Some(place), _) => place + 1,
                    (None, Some((_, &after))) => after,
                    (None, None) if file.is_some_and(|f| module.prelude_files.contains(&f)) => 0,
                    (None, None) => usize::MAX,
                };
                let mut code = Vec::new();
                self.init_range(ctx, start, end, &mut code);
                parts.push((place, code));
            }
            start = end;
        }
        // (Those that only declare functions and types run nothing.)
        let mut idle: Vec<FuncId> = self.lazy_runs.values().copied().collect();
        idle.retain(|f| self.funcs[f.0 as usize].hir.is_none());
        idle.sort_unstable_by_key(|f| f.0);
        for func in idle {
            self.init_lazy_module(ctx, func, n..n);
        }
        parts.sort_by_key(|(place, _)| *place);
        body.extend(parts.into_iter().flat_map(|(_, code)| code));
    }

    /// The code of a module, `items`, as function `func`: a promise when it
    /// waits (a top-level `await`).
    fn init_lazy_module(&mut self, main: &mut FnCtx, func: FuncId, items: std::ops::Range<usize>) {
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
        ctx.boxed_names = main.boxed_names.clone();
        ctx.assigned = main.assigned.clone();
        ctx.declared_globals = main.declared_globals.clone();
        let mode = generator::Mode::Async;
        self.begin_resumable(&mut ctx, mode, Ty::Undefined, Ty::Undefined, Ty::Error);
        let mut body = Vec::new();
        self.init_range(&mut ctx, items.start, items.end, &mut body);
        main.declared_globals.clone_from(&ctx.declared_globals);
        let ret = self.module_run_result();
        let mut f = hir::Function {
            name: self.funcs[func.0 as usize].name.clone(),
            params: Vec::new(),
            ret,
            locals: Vec::new(),
            body,
            span: Span::default(),
            captures: None,
        };
        if f.body.iter().any(hirwalk::stmt_suspends) && !self.has_errors_since(0) {
            // (Its promise is what `import()` waits for.)
            ctx.is_init = false;
            f.ret = self.promise_of(Ty::Undefined, Span::default());
            if let Some(outer) = self.end_resumable(&mut ctx, Ty::Undefined, f.clone()) {
                f = outer;
            }
            f.ret = ret;
        } else {
            let none = mk(ExprKind::Const(hir::Const::Undefined), ret, Span::default());
            f.body.push(hir::Stmt::Return(Some(none)));
        }
        if f.locals.is_empty() {
            f.locals = ctx.locals;
        }
        self.funcs[func.0 as usize].hir = Some(f);
    }

    /// Checks the module's items as [`Checker::init_range`] does, the code
    /// of each file as code that runs once in a program and those that go on
    /// from it.
    fn init_files(&mut self, ctx: &mut FnCtx, body: &mut Vec<hir::Stmt>) {
        let n = self.module.items.len();
        let mut start = 0;
        while start < n {
            let file = (start..n).find_map(|i| self.running_file(i));
            let other = |i: &usize| self.running_file(*i).is_some_and(|f| Some(f) != file);
            let end = (start..n).find(other).unwrap_or(n);
            let mut code = Vec::new();
            self.init_range(ctx, start, end, &mut code);
            start = end;
            let Some((file, key)) = file.and_then(|f| Some((f, self.file_key(f)?))) else {
                body.append(&mut code);
                continue;
            };
            if self.module.prelude_files.contains(&file) {
                // Of the prelude's constants only those are made that
                // something reads: one that nothing did in the program
                // before may be needed now.
                let mut rest = Vec::new();
                for stmt in code {
                    match stmt {
                        hir::Stmt::InitGlobal { global, ref init }
                            if !matches!(init.kind, ExprKind::Const(_))
                                && hirwalk::only_makes_value(init) =>
                        {
                            let info = &self.globals[global.0 as usize];
                            let (name, span) = (info.name.clone(), init.span);
                            let stmt = self.run_once(file, &format!("{key} {name}"), vec![stmt]);
                            body.push(self.constant_init(&name, stmt, span));
                        }
                        stmt => rest.push(stmt),
                    }
                }
                code = rest;
            }
            if !code.is_empty() {
                let stmt = self.run_once(file, &key, code);
                body.push(stmt);
            }
        }
    }

    /// A call of a function of its own that makes the constant `name` with
    /// `stmt` (see [`hir::LAZY_INIT`]).
    fn constant_init(&mut self, name: &str, stmt: hir::Stmt, span: Span) -> hir::Stmt {
        let name = format!("{}{name}>", hir::LAZY_INIT);
        let func = self.push_synth_func(SynthFunc {
            name: name.clone(),
            params: Vec::new(),
            ret: Some(Ty::Void),
            hir: Some(hir::Function {
                name,
                params: Vec::new(),
                ret: Ty::Void,
                locals: Vec::new(),
                body: vec![stmt],
                span,
                captures: None,
            }),
            this_class: None,
            class_scope: None,
        });
        hir::Stmt::Expr(hir::Expr {
            kind: ExprKind::Call {
                func,
                args: Vec::new(),
            },
            ty: Ty::Void,
            span,
        })
    }

    /// Whether function `f` is one of [`Checker::constant_init`].
    fn is_constant_init(&self, f: FuncId) -> bool {
        self.funcs[f.0 as usize].name.starts_with(hir::LAZY_INIT)
    }

    /// The first item before which the signatures waiting for the results
    /// of `waits` can be resolved: after the last module variable (without
    /// a declared type) their bodies use.
    fn late_sig_ready(&self, waits: &[FuncId]) -> usize {
        let module = self.module;
        let mut used = HashSet::default();
        for &w in waits {
            if let FuncSource::Function(i) = self.funcs[w.0 as usize].source {
                if let ast::Item::Function(f) = &module.items[i] {
                    used.extend(closure::names_used(&f.body.stmts));
                }
            }
        }
        let mut ready = 0;
        for (index, item) in module.items.iter().enumerate() {
            if let ast::Item::Stmt(ast::Stmt {
                kind: ast::StmtKind::Let { name, ty: None, .. },
                ..
            }) = item
            {
                let short = name.name.rsplit('.').next().unwrap_or(&name.name);
                if used.contains(&name.name) || used.contains(short) {
                    ready = index + 1;
                }
            }
        }
        ready
    }

    /// Resolves the signatures waiting (see `late_sigs`) to be resolved
    /// before item `index` (all of them past the last item).
    fn resolve_late_sigs(&mut self, index: usize) {
        // (One may need another's: see `settle_sig`.)
        while let Some(i) = self.late_sigs.iter().position(|e| e.2 <= index) {
            let (id, item, _) = self.late_sigs.remove(i);
            self.resolve_late_sig(id, item);
        }
    }

    /// Resolves the signature of function `id` (module item `item`) that
    /// waited (see `late_sigs`).
    pub(super) fn resolve_late_sig(&mut self, id: FuncId, item: usize) {
        let module = self.module;
        let ast::Item::Function(f) = &module.items[item] else {
            return;
        };
        let ns = self.item_ns(item);
        self.with_ns(ns, |this| {
            let params = this.param_list_types(&f.params);
            let ret = f.ret.as_ref().map(|t| this.resolve_type(t));
            let sigs = this.pending_sigs(&f.params, f.ret.as_ref(), &f.overloads, Vec::new());
            this.register_sigs(id, sigs);
            let info = &mut this.funcs[id.0 as usize];
            info.params = params;
            if ret.is_some() {
                info.ret = ret;
            }
        });
    }

    /// The type of `init` (whose closures refer to the variable it
    /// initializes) from a first pass, or `None` if it has errors.
    pub(crate) fn self_referring_type(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        init: &ast::Expr,
    ) -> Option<Ty> {
        // A function whose parameter and return types are all written:
        // its type, as TypeScript takes it (before checking its body).
        if let ast::ExprKind::Lambda(lam) = &init.kind {
            if !lam.is_generator && lam.params.iter().all(|p| p.ty.is_some()) {
                let (params, _) = self.closure_param_types(&lam.params, None);
                let rest = lam.params.last().is_some_and(|p| p.rest);
                if let Some(r) = &lam.ret {
                    let ret = self.resolve_type(r);
                    return (ret != Ty::Error).then(|| Ty::func_rest(params, ret, rest));
                }
                // Without a return type: inferred by a first pass in which
                // its own calls have type `never` (as for a function
                // declaration calling itself).
                // (`Promise<never>` for an `async` one: `const step = async ()
                // => { ...; setTimeout(step, 100); }`.)
                let never = if lam.is_async {
                    self.promise_of(Ty::Never, init.span)
                } else {
                    Ty::Never
                };
                let guess = Ty::func_rest(params.clone(), never, rest);
                let name = closure::own_ident(name);
                let mut ty = None;
                self.probe(ctx, Some(init.span), |this, ctx| {
                    ctx.scopes.push(HashMap::default());
                    let local = ctx.add_local(&name.name, guess);
                    this.declare_local(
                        ctx,
                        &name,
                        Binding::Local {
                            id: local,
                            mutable: false,
                        },
                    );
                    ty = Some(this.check_expr(ctx, init, None).ty);
                    ctx.scopes.pop();
                });
                let ret = ty.and_then(|t| t.signature()).map(|(_, r)| r)?;
                return (ret != Ty::Error && ret != Ty::Never && ret != never)
                    .then(|| Ty::func_rest(params, ret, rest));
            }
        }
        let mut ty = None;
        self.probe(ctx, Some(init.span), |this, ctx| {
            ty = Some(this.check_expr(ctx, init, None).ty);
        });
        // (Of a function with an error in its signature, the check that
        // follows reports it.)
        let wrong = |t: Ty| {
            t.signature()
                .is_some_and(|(params, ret)| params.contains(&Ty::Error) || ret == Ty::Error)
        };
        let known = |ty: Option<Ty>| ty.filter(|&t| t != Ty::Error && t.is_value() && !wrong(t));
        if let Some(t) = known(ty) {
            return Some(t);
        }
        // (No overload took a closure using the variable, whose type is not
        // known: again with one of any type.)
        ty = None;
        let name = closure::own_ident(name);
        self.probe(ctx, Some(init.span), |this, ctx| {
            ctx.scopes.push(HashMap::default());
            let id = ctx.add_local(&name.name, Ty::Any);
            let mutable = false;
            this.declare_local(ctx, &name, Binding::Local { id, mutable });
            ty = Some(this.check_expr(ctx, init, None).ty);
            ctx.scopes.pop();
        });
        known(ty).filter(|t| *t != Ty::Any)
    }

    /// Checks module items `start..end` as part of the init function,
    /// wrapping remaining items in `try / finally` for top-level `using` /
    /// `await using` declarations.
    fn init_range(&mut self, ctx: &mut FnCtx, start: usize, end: usize, body: &mut Vec<hir::Stmt>) {
        let module = self.module;
        for (index, item) in module.items.iter().enumerate().take(end).skip(start) {
            self.resolve_late_sigs(index);
            if let ast::Item::Stmt(stmt) = item {
                if let ast::StmtKind::Using {
                    name,
                    ty,
                    init,
                    is_async,
                } = &stmt.kind
                {
                    let decl = ast::Stmt {
                        kind: ast::StmtKind::Let {
                            kind: ast::LetKind::Const,
                            name: name.clone(),
                            ty: ty.clone(),
                            init: Some(init.clone()),
                        },
                        span: stmt.span,
                    };
                    self.check_stmt(ctx, &decl, body);
                    let finally_ast = self.build_dispose_block(ctx, name, *is_async, stmt.span);
                    let mut try_body = Vec::new();
                    self.init_range(ctx, index + 1, end, &mut try_body);
                    let mut fin_body = Vec::new();
                    self.check_stmts(ctx, &finally_ast.stmts, &mut fin_body);
                    body.push(hir::Stmt::Try {
                        body: try_body,
                        catch: None,
                        finally: (!fin_body.is_empty()).then_some(fin_body),
                    });
                    return;
                }
                if let Some(at) = evolve::evolving_decl(stmt) {
                    if !ctx.evolved.contains_key(&at) {
                        let range = Span::new(stmt.span.file, stmt.span.start, u32::MAX);
                        self.probe(ctx, Some(range), |this, ctx| {
                            let mut scratch = Vec::new();
                            for i in index..end {
                                this.init_item(ctx, i, &mut scratch);
                            }
                        });
                    }
                }
            }
            self.init_item(ctx, index, body);
        }
    }

    /// Checks module item `index` as part of the init function. (Nothing is
    /// kept of a module imported for its types: it does not run.)
    fn init_item(&mut self, ctx: &mut FnCtx, index: usize, body: &mut Vec<hir::Stmt>) {
        let module = self.module;
        let item = &module.items[index];
        self.ns = self.item_ns(index);
        let file_ns = self.ns.split('.').next().unwrap_or_default();
        let mut dropped = Vec::new();
        let body = match module.types_only.iter().any(|ns| ns == file_ns) {
            true => &mut dropped,
            false => body,
        };
        if let ast::Item::Class(c) = item {
            self.init_statics(ctx, c, body);
            return;
        }
        let ast::Item::Stmt(stmt) = item else {
            return;
        };
        if let ast::StmtKind::Let {
            kind, name, init, ..
        } = &stmt.kind
        {
            if self.renamed_generics.contains(&index) {
                return;
            }
            let id = self.let_globals[&index];
            if *kind == ast::LetKind::Const {
                if let Some(init_e) = init {
                    if let Some(c) = self.const_of(ctx, init_e) {
                        self.const_globals.insert(id, c);
                    }
                }
            }
            let mut declared = self.globals[id.0 as usize].ty;
            let evolving = evolve::evolving_decl(stmt).filter(|_| declared.is_none());
            if let Some(at) = evolving {
                declared = self.evolving_type(ctx, at, init.is_none());
                self.globals[id.0 as usize].ty = declared;
                if ctx.probing {
                    let slot = evolve::Slot::Global(id);
                    ctx.evolving.push((slot, at));
                    if init.is_none() && *kind != ast::LetKind::Var {
                        ctx.narrow
                            .insert(crate::types::narrow::NKey::Unassigned(slot), Ty::Never);
                    }
                }
            }
            let Some(init) = init else {
                // `let x: T;`: `undefined` until assigned.
                match declared {
                    Some(t) => {
                        if t.is_reference() && !t.is_nullable() {
                            self.globals[id.0 as usize].maybe_unset = true;
                        }
                        ctx.declared_globals[id.0 as usize] = true;
                        body.push(hir::Stmt::InitGlobal {
                            global: id,
                            init: self.missing_value(t, name.span),
                        });
                    }
                    None => self.needs_type_or_value(name),
                }
                return;
            };
            // A closure in the initializer refers to the variable: its type
            // is that of a first pass over the initializer.
            if declared.is_none() && closure::refers_in_closure(&name.name, init) {
                declared = self.self_referring_type(ctx, name, init);
                self.globals[id.0 as usize].ty = declared;
            }
            // (An object literal constant in the layout of an interface: the
            // literal itself, without `as const`.)
            let init = match self.literal_globals.get(&id) {
                Some(s) if self.layout_hints.contains_key(s) => {
                    object_literal_init(init).unwrap_or(init)
                }
                _ => init,
            };
            let value = match declared {
                Some(t) => {
                    let e = self.check_expr_for(ctx, init, t);
                    let it = e.ty;
                    let e = self.coerce_value(ctx, e, t);
                    // (Not to `null` / `undefined` alone when functions assign
                    // it: `let sink: S | null = null` then `sink!`, which
                    // TypeScript takes as `never` and erases.)
                    let assigned = ctx.assigned.by_closure(&name.name);
                    let nullish = |n: Ty| {
                        n.members()
                            .iter()
                            .all(|m| matches!(*m, Ty::Null | Ty::Undefined))
                    };
                    if let Some(n) = self
                        .declared_narrowing(it, t)
                        .filter(|&n| !(assigned && nullish(n)))
                    {
                        ctx.narrow.insert(narrow::NKey::Global(id), n);
                    }
                    e
                }
                None => {
                    self.keep_literals = *kind == ast::LetKind::Const;
                    let e = self.check_expr(ctx, init, None);

                    self.storable(e)
                }
            };
            // (A symbol: known by the name its properties have here.)
            let named = (*kind == ast::LetKind::Const && self.is_symbol(value.ty))
                .then(|| crate::types::symkeys::unique_symbol_key(&name.name, init));
            let value = match named.flatten() {
                Some(name) => {
                    let args = vec![value, Self::str_const(&name, init.span)];
                    self.call_prelude_fn_hir(
                        crate::types::prelude::PreludeFn::NamedSymbol,
                        &[],
                        args,
                        init.span,
                    )
                }
                None => value,
            };
            if declared.is_none() {
                self.globals[id.0 as usize].ty = Some(value.ty);
            }
            ctx.declared_globals[id.0 as usize] = true;
            body.push(hir::Stmt::InitGlobal {
                global: id,
                init: value,
            });
        } else {
            self.check_stmt(ctx, stmt, body);
            // (Top-level `const` destructuring: its module variables.)
            for (name, id) in self
                .pattern_globals
                .get(&index)
                .cloned()
                .unwrap_or_default()
            {
                let Some(Binding::Local { id: local, .. }) = self.lookup(ctx, &name) else {
                    continue;
                };
                let ty = ctx.locals[local.0 as usize].ty;
                self.globals[id.0 as usize].ty = Some(ty);
                ctx.declared_globals[id.0 as usize] = true;
                body.push(hir::Stmt::InitGlobal {
                    global: id,
                    init: hir::Expr {
                        kind: ExprKind::Load(hir::Place::Local(local)),
                        ty,
                        span: stmt.span,
                    },
                });
            }
        }
    }

    /// Moves the making of the prelude's constants out of the module's
    /// code, each into a function of its own (see [`hir::LAZY_INIT`]).
    pub(super) fn split_constants(&self, init: &mut hir::Function, funcs: &mut Vec<hir::Function>) {
        for stmt in &mut init.body {
            let hir::Stmt::InitGlobal {
                global,
                init: value,
            } = stmt
            else {
                continue;
            };
            let global = &self.globals[global.0 as usize];
            if !self.in_prelude(global.span)
                || matches!(value.kind, ExprKind::Const(_))
                || !hirwalk::only_makes_value(value)
            {
                continue;
            }
            let span = value.span;
            let call = hir::Expr {
                kind: ExprKind::Call {
                    func: FuncId(funcs.len() as u32),
                    args: Vec::new(),
                },
                ty: Ty::Void,
                span,
            };
            funcs.push(hir::Function {
                name: format!("{}{}>", hir::LAZY_INIT, global.name),
                params: Vec::new(),
                ret: Ty::Void,
                locals: Vec::new(),
                body: vec![std::mem::replace(stmt, hir::Stmt::Expr(call))],
                span,
                captures: None,
            });
        }
    }

    /// Initializes the static fields of a class in the module init code.
    fn init_statics(&mut self, ctx: &mut FnCtx, c: &ast::ClassDecl, body: &mut Vec<hir::Stmt>) {
        let Some(Binding::Class(idx)) = self.decl_binding(&c.name) else {
            return;
        };
        self.init_statics_for(ctx, idx, c, body);
    }

    /// `static x?: T;` and `static x: T;`: `undefined` until it is set.
    fn uninitialized_static(
        &mut self,
        ctx: &mut FnCtx,
        f: &ast::FieldDecl,
        global: hir::GlobalId,
        declared: Option<Ty>,
        body: &mut Vec<hir::Stmt>,
    ) {
        let ty = declared.unwrap_or(Ty::Any);
        if let Some(slot) = ctx.declared_globals.get_mut(global.0 as usize) {
            *slot = true;
        }
        self.globals[global.0 as usize].maybe_unset = ty.is_reference() && !ty.is_nullable();
        let init = self.missing_value(ty, f.span);
        body.push(hir::Stmt::InitGlobal { global, init });
    }

    pub(crate) fn init_statics_for(
        &mut self,
        ctx: &mut FnCtx,
        idx: usize,
        c: &ast::ClassDecl,
        body: &mut Vec<hir::Stmt>,
    ) {
        let env = self.classes[idx].type_args.clone();
        self.with_type_env(&env, |this| {
            for (i, f) in c.fields.iter().enumerate() {
                this.static_blocks(ctx, idx, c, i..i + 1, body);
                if !f.is_static {
                    continue;
                }
                let Some(class::StaticMember::Field { global, .. }) =
                    this.classes[idx].statics.get(&f.name.name).copied()
                else {
                    continue;
                };
                let declared = this.globals[global.0 as usize].ty;
                let Some(init) = &f.init else {
                    this.uninitialized_static(ctx, f, global, declared, body);
                    continue;
                };
                let saved = ctx.class_scope.replace(idx);
                let outer = ctx.static_this.replace(idx);
                let value = match declared {
                    Some(t) => this.check_expr_coerce(ctx, init, t),
                    None => {
                        this.keep_literals = f.readonly;
                        let e = this.check_expr(ctx, init, None);

                        this.storable(e)
                    }
                };
                ctx.class_scope = saved;
                ctx.static_this = outer;
                if declared.is_none() {
                    this.globals[global.0 as usize].ty = Some(value.ty);
                }
                if let Some(slot) = ctx.declared_globals.get_mut(global.0 as usize) {
                    *slot = true;
                }
                body.push(hir::Stmt::InitGlobal {
                    global,
                    init: value,
                });
            }
            this.static_blocks(ctx, idx, c, c.fields.len()..usize::MAX, body);
        });
    }

    /// The `static { ... }` blocks of `c` placed before a field in `at`.
    pub(super) fn static_blocks(
        &mut self,
        ctx: &mut FnCtx,
        idx: usize,
        c: &ast::ClassDecl,
        at: std::ops::Range<usize>,
        body: &mut Vec<hir::Stmt>,
    ) {
        for (pos, block) in &c.static_blocks {
            if !at.contains(pos) {
                continue;
            }
            let saved = ctx.class_scope.replace(idx);
            let outer = ctx.static_this.replace(idx);
            let s = ast::Stmt {
                kind: ast::StmtKind::Block(block.clone()),
                span: block.span,
            };
            self.check_stmt(ctx, &s, body);
            ctx.class_scope = saved;
            ctx.static_this = outer;
        }
    }
}
