//! Closures: arrow functions, function expressions, nested function
//! declarations, function values and captured variables.
//!
//! A closure captures each outer variable it uses. Variables that are
//! assigned anywhere and referenced from a nested function are *boxed*
//! (stored in a heap box that the closures share); all others are copied
//! into the closure when it is created. Which names are boxed is decided
//! by a conservative syntactic analysis of the function body.

use tsl_diagnostics::map::{HashMap, HashSet};

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty};
use tsl_syntax::ast;

use crate::{destructure::name_expr, Binding, Checker, FnCtx, RetMode};

#[derive(Debug, Clone, Copy)]
pub(crate) enum CaptureSource {
    /// A local of the enclosing function.
    Local(LocalId),
    /// A capture of the enclosing closure.
    Capture(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct CaptureInfo {
    pub name: String,
    pub source: CaptureSource,
    pub ty: Ty,
    pub boxed: bool,
    pub mutable: bool,
}

fn mk(kind: ExprKind, ty: Ty, span: Span) -> hir::Expr {
    hir::Expr { kind, ty, span }
}

fn error_expr(span: Span) -> hir::Expr {
    mk(ExprKind::Const(hir::Const::Bool(false)), Ty::Error, span)
}

/// Names that must be boxed in a function: assigned somewhere and
/// referenced from a nested function.
///
/// Parameters are covered as well: they are boxed when their name is
/// assigned in the body and referenced from a nested function.
pub(crate) fn boxed_names(_params: &[ast::Param], body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker::default();
    w.stmts(body);
    w.nested.intersection(&w.assigned).cloned().collect()
}

/// Names a nested function in `body` assigns (a variable read by closures
/// alone keeps the narrowing of the function it belongs to).
pub(crate) fn closure_assigned(body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker::default();
    w.stmts(body);
    w.nested_assigned
}

/// [`closure_assigned`] of a module: its top-level statements `top` and its
/// functions.
pub(crate) fn closure_assigned_by<'a>(
    top: &[ast::Stmt],
    functions: impl Iterator<Item = &'a ast::FnDecl>,
) -> HashSet<String> {
    let mut w = Walker::default();
    for f in functions {
        w.function(&f.params, |w| w.stmts(&f.body.stmts));
    }
    w.stmts(top);
    w.nested_assigned
}

/// [`closure_assigned`] of an expression body.
pub(crate) fn closure_assigned_expr(e: &ast::Expr) -> HashSet<String> {
    let mut w = Walker::default();
    w.expr(e);
    w.nested_assigned
}

pub(crate) fn boxed_names_expr(e: &ast::Expr) -> HashSet<String> {
    let mut w = Walker::default();
    w.expr(e);
    w.nested.intersection(&w.assigned).cloned().collect()
}

/// The names a function body refers to (also in nested functions).
pub(crate) fn names_used(body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker {
        depth: 1,
        ..Walker::default()
    };
    w.stmts(body);
    w.nested
}

/// Whether a function inside `e` refers to `name` (a variable used in its
/// own initializer, e.g. `const t = setInterval(() => clearInterval(t))`).
pub(crate) fn refers_in_closure(name: &str, e: &ast::Expr) -> bool {
    let mut w = Walker::default();
    w.expr(e);
    w.nested.contains(name)
}

/// The order in which to check a statement list so that function
/// declarations are hoisted as in JavaScript (`None`: as written). A
/// function declaration moves to the front of its block unless it refers
/// to a variable or class declared in the block (its captures must exist
/// when the closure is created): it then moves to just before the first
/// statement referring to it when what it refers to of the block is
/// declared before that, and otherwise stays in place. Hoisted functions
/// are ordered so that one referring to another comes after it.
pub(crate) fn hoist_order(stmts: &[ast::Stmt]) -> Option<Vec<usize>> {
    let funcs: Vec<usize> = (0..stmts.len())
        .filter(|&i| matches!(stmts[i].kind, ast::StmtKind::Function(_)))
        .collect();
    // Nothing to do when the functions are already first.
    if funcs.iter().enumerate().all(|(k, &i)| k == i) {
        return None;
    }
    // Where each variable, class and function of the block is declared.
    let mut decl_of: HashMap<String, usize> = HashMap::default();
    for (i, s) in stmts.iter().enumerate() {
        match &s.kind {
            ast::StmtKind::Let { name, .. }
            | ast::StmtKind::LocalClass { name, .. }
            | ast::StmtKind::LocalGenericFn { name, .. } => {
                decl_of.entry(name.name.clone()).or_insert(i);
            }
            ast::StmtKind::LetPattern { pattern, .. } => {
                let mut names = Vec::new();
                crate::generator::pattern_names(pattern, &mut names);
                for n in names {
                    decl_of.entry(n.name).or_insert(i);
                }
            }
            _ => {}
        }
    }
    let declared: HashSet<String> = decl_of.keys().cloned().collect();
    let mut all: Vec<(usize, String, HashSet<String>)> = Vec::new();
    for &i in &funcs {
        let ast::StmtKind::Function(f) = &stmts[i].kind else {
            unreachable!("a function declaration")
        };
        let mut w = Walker {
            depth: 1,
            ..Walker::default()
        };
        w.stmts(&f.body.stmts);
        decl_of.entry(f.name.name.clone()).or_insert(i);
        all.push((i, f.name.name.clone(), w.nested));
    }
    let mut left: Vec<(usize, String, HashSet<String>)> = all
        .iter()
        .filter(|(_, _, refs)| refs.is_disjoint(&declared))
        .cloned()
        .collect();
    // A function referring to one that stays in place stays as well (it
    // would be checked before the other is declared).
    loop {
        let staying: HashSet<String> = all
            .iter()
            .filter(|(i, ..)| !left.iter().any(|(k, ..)| k == i))
            .map(|(_, name, _)| name.clone())
            .collect();
        let before = left.len();
        left.retain(|(_, _, refs)| refs.is_disjoint(&staying));
        if left.len() == before {
            break;
        }
    }
    let staying: Vec<(usize, String, HashSet<String>)> = all
        .into_iter()
        .filter(|(i, ..)| !left.iter().any(|(k, ..)| k == i))
        .collect();
    // Functions another one refers to first (as written in a cycle).
    let mut order: Vec<usize> = Vec::new();
    while !left.is_empty() {
        let ready = (0..left.len())
            .find(|&k| {
                let refs = &left[k].2;
                left.iter()
                    .enumerate()
                    .all(|(m, (_, name, _))| m == k || !refs.contains(name))
            })
            .unwrap_or(0);
        order.push(left.remove(ready).0);
    }
    let rest: Vec<usize> = (0..stmts.len()).filter(|i| !order.contains(i)).collect();
    order.extend(rest);
    // The others: before the first statement referring to them, when what
    // they refer to of the block is declared before it (`effect(() =>
    // refresh()); function refresh() { … }`).
    if !staying.is_empty() {
        let uses: Vec<HashSet<String>> = stmts
            .iter()
            .map(|s| {
                let mut w = Walker {
                    depth: 1,
                    ..Walker::default()
                };
                w.stmt(s);
                w.nested
            })
            .collect();
        let pos = |order: &[usize], i: usize| order.iter().position(|&x| x == i).expect("in order");
        loop {
            let mut moved = false;
            for (k, name, refs) in &staying {
                let at = pos(&order, *k);
                let Some(first) = (0..at).find(|&p| uses[order[p]].contains(name)) else {
                    continue;
                };
                let ready = refs.iter().all(|r| match decl_of.get(r) {
                    Some(&d) if d != *k => pos(&order, d) < first,
                    _ => true,
                });
                if ready {
                    let x = order.remove(at);
                    order.insert(first, x);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }
    if order.iter().enumerate().all(|(k, &i)| k == i) {
        return None;
    }
    Some(order)
}

/// Forward references in a statement list: declarations a nested
/// function in an earlier statement refers to (`const run = () =>
/// shell(); const shell = () => …`).
pub(crate) struct ForwardRefs {
    /// `(index of the first statement referring to it, index of the
    /// declaration)`.
    pub first: Vec<(usize, usize)>,
    /// For each statement, the names nested functions in it refer to.
    pub refs: Vec<HashSet<String>>,
    /// The index of each variable or function declaration, by name.
    pub decls: HashMap<String, usize>,
}

impl ForwardRefs {
    /// The declarations to declare before statement `i`: those first
    /// referred to there, and (for their types) the later declarations
    /// they refer to, in the order written.
    pub fn before(&self, i: usize) -> Vec<usize> {
        let mut set: Vec<usize> = self
            .first
            .iter()
            .filter(|(at, _)| *at == i)
            .map(|&(_, j)| j)
            .collect();
        let mut k = 0;
        while k < set.len() {
            for name in &self.refs[set[k]] {
                if let Some(&d) = self.decls.get(name) {
                    if d > i && !set.contains(&d) {
                        set.push(d);
                    }
                }
            }
            k += 1;
        }
        set.sort_unstable();
        set
    }
}

/// The [`ForwardRefs`] of `stmts`.
pub(crate) fn forward_refs(stmts: &[ast::Stmt]) -> ForwardRefs {
    let mut refs: Vec<HashSet<String>> = Vec::with_capacity(stmts.len());
    let mut first = Vec::new();
    let mut decls = HashMap::default();
    for (j, s) in stmts.iter().enumerate() {
        let name = match &s.kind {
            ast::StmtKind::Let {
                kind: ast::LetKind::Const | ast::LetKind::Let,
                name,
                init: Some(_),
                ..
            } => Some(&name.name),
            ast::StmtKind::Function(f) if !f.is_async && !f.generator && f.overloads.is_empty() => {
                Some(&f.name.name)
            }
            _ => None,
        };
        if let Some(name) = name {
            decls.entry(name.clone()).or_insert(j);
            if let Some(i) = refs.iter().position(|r| r.contains(name)) {
                first.push((i, j));
            }
        }
        let mut w = Walker::default();
        w.stmt(s);
        refs.push(w.nested);
    }
    ForwardRefs { first, refs, decls }
}

/// The target of `ref={v}` in a JSX element's call (`v` a name or a
/// field), which may be assigned the element's node.
pub(crate) fn jsx_ref_target(call: &ast::Expr) -> Option<&ast::Expr> {
    let ast::ExprKind::Call { args, .. } = &call.kind else {
        return None;
    };
    let [arg] = args.as_slice() else {
        return None;
    };
    let ast::ExprKind::Object(props) = &arg.kind else {
        return None;
    };
    let (_, v) = props.iter().find(|(k, _)| k.name == "ref")?;
    matches!(
        v.kind,
        ast::ExprKind::Ident(_)
            | ast::ExprKind::Member {
                optional: false,
                ..
            }
            | ast::ExprKind::Index {
                optional: false,
                ..
            }
    )
    .then_some(v)
}

#[derive(Default)]
struct Walker {
    depth: usize,
    nested: HashSet<String>,
    assigned: HashSet<String>,
    /// Names assigned inside nested functions.
    nested_assigned: HashSet<String>,
    /// Inside nested functions: the names their scopes declare, which
    /// hide the enclosing function's variables of those names.
    scopes: Vec<HashSet<String>>,
    /// For each statement list being walked: the names nested functions
    /// in its statements walked so far refer to.
    earlier: Vec<HashSet<String>>,
}

impl Walker {
    /// Whether `name` is a variable of the nested function being walked.
    fn shadowed(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    /// Declares `name` in the innermost scope of a nested function.
    fn declare(&mut self, name: &str) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name.to_string());
        }
    }

    /// Runs `f` in a new scope (inside nested functions only).
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        let nested = self.depth > 0;
        if nested {
            self.scopes.push(HashSet::default());
        }
        f(self);
        if nested {
            self.scopes.pop();
        }
    }

    /// A nested function with parameters `params`.
    fn function(&mut self, params: &[ast::Param], f: impl FnOnce(&mut Self)) {
        self.depth += 1;
        let mut names = HashSet::default();
        for p in params {
            names.insert(p.name.name.clone());
            if let Some(pat) = &p.pattern {
                let mut ns = Vec::new();
                crate::generator::pattern_names(pat, &mut ns);
                names.extend(ns.into_iter().map(|n| n.name));
            }
        }
        self.scopes.push(names);
        for p in params {
            if let Some(d) = &p.default {
                self.expr(d);
            }
        }
        f(self);
        self.scopes.pop();
        self.depth -= 1;
    }

    fn stmts(&mut self, stmts: &[ast::Stmt]) {
        // (In the order they are checked in, hoisted functions first.)
        let order: Vec<usize> = hoist_order(stmts).unwrap_or_else(|| (0..stmts.len()).collect());
        self.earlier.push(HashSet::default());
        for i in order {
            let outer = std::mem::take(&mut self.nested);
            self.stmt(&stmts[i]);
            let added = std::mem::replace(&mut self.nested, outer);
            if let Some(e) = self.earlier.last_mut() {
                e.extend(added.iter().cloned());
            }
            self.nested.extend(added);
        }
        self.earlier.pop();
    }

    /// A variable or function declared after a nested function in an
    /// earlier statement of its list referring to it: assigned after that
    /// function captured it (see `Checker::forward_decls`).
    fn declared_late(&mut self, name: &str) {
        if self.earlier.last().is_some_and(|e| e.contains(name)) {
            self.assigned.insert(name.to_string());
        }
    }

    fn stmt(&mut self, s: &ast::Stmt) {
        use ast::StmtKind as S;
        match &s.kind {
            S::Let { init, name, .. } => {
                self.declared_late(&name.name);
                self.declare(&name.name);
                if let Some(e) = init {
                    // `const t = setInterval(() => clearInterval(t))`: the
                    // variable is assigned after the closure captures it.
                    if refers_in_closure(&name.name, e) {
                        self.assigned.insert(name.name.clone());
                    }
                    self.expr(e);
                }
            }
            S::Using { init, name, .. } => {
                if refers_in_closure(&name.name, init) {
                    self.assigned.insert(name.name.clone());
                }
                self.expr(init);
            }
            S::Expr(e) => self.expr(e),
            S::Return(e) => {
                if let Some(e) = e {
                    self.expr(e);
                }
            }
            S::If { cond, then, else_ } => {
                self.expr(cond);
                self.stmt(then);
                if let Some(e) = else_ {
                    self.stmt(e);
                }
            }
            S::While { cond, body } | S::DoWhile { body, cond } => {
                self.expr(cond);
                self.stmt(body);
            }
            S::For {
                init,
                cond,
                update,
                body,
            } => self.scoped(|w| {
                if let Some(i) = init {
                    w.stmt(i);
                }
                if let Some(c) = cond {
                    w.expr(c);
                }
                if let Some(u) = update {
                    w.expr(u);
                }
                w.stmt(body);
            }),
            S::Block(b) => self.scoped(|w| w.stmts(&b.stmts)),
            S::Labeled { body, .. } => self.stmt(body),
            S::ForOf {
                name,
                iterable,
                body,
                ..
            } => {
                self.expr(iterable);
                self.scoped(|w| {
                    w.declare(&name.name);
                    w.stmt(body);
                });
            }
            S::ForIn {
                name, object, body, ..
            } => {
                self.expr(object);
                self.scoped(|w| {
                    w.declare(&name.name);
                    w.stmt(body);
                });
            }
            S::LetPattern { init, pattern, .. } => {
                self.expr(init);
                self.pattern(pattern, false);
                let mut ns = Vec::new();
                crate::generator::pattern_names(pattern, &mut ns);
                for n in ns {
                    self.declare(&n.name);
                }
            }
            S::Switch { disc, cases } => {
                self.expr(disc);
                for c in cases {
                    if let Some(t) = &c.test {
                        self.expr(t);
                    }
                    self.stmts(&c.body);
                }
            }
            S::Function(f) => {
                self.declared_late(&f.name.name);
                self.declare(&f.name.name);
                self.function(&f.params, |w| w.stmts(&f.body.stmts));
            }
            S::Throw(e) => self.expr(e),
            S::Try {
                body,
                catch,
                finally,
            } => {
                self.scoped(|w| w.stmts(&body.stmts));
                if let Some(c) = catch {
                    self.scoped(|w| {
                        if let Some((p, _)) = &c.param {
                            w.declare(&p.name);
                        }
                        w.stmts(&c.body.stmts);
                    });
                }
                if let Some(b) = finally {
                    self.scoped(|w| w.stmts(&b.stmts));
                }
            }
            // The class's methods are nested functions.
            S::LocalClass { uses, assigns, .. } => {
                self.nested.extend(uses.iter().cloned());
                self.assigned.extend(assigns.iter().cloned());
            }
            S::LocalGenericFn { .. } | S::LocalType { .. } => {}
            S::Break(_) | S::Continue(_) | S::Empty => {}
        }
    }

    /// The defaults of a pattern, and (in assignments) its targets.
    fn pattern(&mut self, p: &ast::Pattern, assigns: bool) {
        match p {
            ast::Pattern::Target(t) => {
                if assigns {
                    self.target(t);
                    self.expr(t);
                }
            }
            ast::Pattern::Array { elems, rest, .. } => {
                for el in elems.iter().flatten() {
                    if let Some(d) = &el.default {
                        self.expr(d);
                    }
                    self.pattern(&el.pattern, assigns);
                }
                if let Some(r) = rest {
                    self.pattern(r, assigns);
                }
            }
            ast::Pattern::Object { props, rest, .. } => {
                for (_, el) in props {
                    if let Some(d) = &el.default {
                        self.expr(d);
                    }
                    self.pattern(&el.pattern, assigns);
                }
                if let Some(r) = rest {
                    self.pattern(r, assigns);
                }
            }
        }
    }

    fn target(&mut self, t: &ast::Expr) {
        if let ast::ExprKind::Ident(id) = &t.kind {
            if self.shadowed(&id.name) {
                return;
            }
            self.assigned.insert(id.name.clone());
            if self.depth > 0 {
                self.nested_assigned.insert(id.name.clone());
            }
            if self.depth > 0 {
                self.nested.insert(id.name.clone());
            }
        } else {
            self.expr(t);
        }
    }

    fn expr(&mut self, e: &ast::Expr) {
        use ast::ExprKind as E;
        match &e.kind {
            E::Ident(id) => {
                if self.depth > 0 && !self.shadowed(&id.name) {
                    self.nested.insert(id.name.clone());
                }
            }
            E::Assign { target, value, .. } => {
                self.target(target);
                self.expr(value);
            }
            E::Update { target, .. } => self.target(target),
            E::Lambda(l) => {
                self.function(&l.params, |w| match &l.body {
                    ast::LambdaBody::Expr(x) => w.expr(x),
                    ast::LambdaBody::Block(b) => w.stmts(&b.stmts),
                });
            }
            E::Template { exprs, .. } => exprs.iter().for_each(|x| self.expr(x)),
            E::Unary { expr, .. } => self.expr(expr),
            E::Binary { lhs, rhs, .. } | E::Logical { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            E::Call { callee, args, .. } => {
                self.expr(callee);
                args.iter().for_each(|x| self.expr(x));
            }
            E::Cond { cond, then, else_ } => {
                self.expr(cond);
                self.expr(then);
                self.expr(else_);
            }
            E::Member { object, .. } => self.expr(object),
            E::Index { object, index, .. } => {
                self.expr(object);
                self.expr(index);
            }
            E::Array(items) => items.iter().for_each(|x| self.expr(x)),
            E::Object(props) => props.iter().for_each(|(_, x)| self.expr(x)),
            E::ObjectComputed(entries) => {
                for entry in entries {
                    match entry {
                        ast::ObjEntry::Named(_, v) | ast::ObjEntry::Spread(v) => self.expr(v),
                        ast::ObjEntry::Computed(k, v) => {
                            self.expr(k);
                            self.expr(v);
                        }
                    }
                }
            }
            E::Mapped { source, value, .. } => {
                self.expr(source);
                self.expr(value);
            }
            E::New { class, args, .. } => {
                if self.depth > 0 {
                    let head = class.name.split('.').next().unwrap_or(&class.name);
                    self.nested.insert(head.to_string());
                }
                args.iter().for_each(|x| self.expr(x));
            }
            E::NewExpr { callee, args, .. } => {
                self.expr(callee);
                args.iter().for_each(|x| self.expr(x));
            }
            E::InstanceOf { expr, class } => {
                self.expr(expr);
                if self.depth > 0 {
                    let head = class.name.split('.').next().unwrap_or(&class.name);
                    self.nested.insert(head.to_string());
                }
            }
            E::InstanceOfExpr { expr, rhs } => {
                self.expr(expr);
                self.expr(rhs);
            }
            E::NonNull(x)
            | E::Chain(x)
            | E::As { expr: x, .. }
            | E::Satisfies { expr: x, .. }
            | E::ConstAssert(x)
            | E::Instantiation { expr: x, .. }
            | E::Spread(x) => self.expr(x),
            // (Compiled when parsed, see `tsl_syntax::jsx`.)
            E::JsxElement(_) => {}
            E::Jsx(x, _) => {
                self.expr(x);
                // (`ref={v}` may be assigned the node by a function, see
                // `jsx_ref_assign`.)
                if let Some(t) = jsx_ref_target(x) {
                    self.function(&[], |w| w.target(t));
                }
            }
            E::Comma(items) => items.iter().for_each(|x| self.expr(x)),
            E::Await(x) => self.expr(x),
            E::BigInt(_) => {}
            E::Yield { arg, .. } => {
                if let Some(a) = arg {
                    self.expr(a);
                }
            }
            E::AssignPattern { pattern, value } => {
                self.expr(value);
                self.pattern(pattern, true);
            }
            E::ClassExpr { uses, assigns, .. } => {
                self.nested.extend(uses.iter().cloned());
                self.assigned.extend(assigns.iter().cloned());
            }
            E::Number { .. } | E::Bool(_) | E::Str(_) | E::This | E::Super | E::Null => {}
        }
    }
}

impl Checker<'_> {
    /// Resolves a name, capturing it from enclosing functions when the
    /// current function is a closure.
    pub(crate) fn resolve_name(&mut self, ctx: &mut FnCtx, name: &str) -> Option<Binding> {
        for scope in ctx.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(*b);
            }
        }
        if let Some((n, _)) = &ctx.self_name {
            if n == name {
                return Some(Binding::SelfFn);
            }
        }
        if ctx.is_lambda {
            if let Some(i) = self.capture(ctx, name) {
                return Some(Binding::Captured(i));
            }
        }
        // A variable a local class captures: read from its hidden field.
        if self.is_class_capture(ctx, name) {
            return None;
        }
        self.module_get(name)
    }

    /// Captures `name` from the enclosing functions, if it is a local there.
    pub(crate) fn capture(&mut self, ctx: &mut FnCtx, name: &str) -> Option<u32> {
        if let Some(i) = ctx.captures.iter().position(|c| c.name == name) {
            return Some(i as u32);
        }
        if !ctx.is_lambda || (name == "this" && !ctx.lexical_this) {
            return None;
        }
        let level = self.outer.len().checked_sub(1)?;
        let (source, ty, boxed, mutable) = self.capture_from(level, name)?;
        ctx.captures.push(CaptureInfo {
            name: name.to_string(),
            source,
            ty,
            boxed,
            mutable,
        });
        let index = ctx.captures.len() as u32 - 1;
        if ctx.inherits_fields && !boxed {
            let facts = inherited_fields(&self.outer[level], source, index);
            ctx.narrow.extend(facts);
        }
        Some(index)
    }

    fn capture_from(
        &mut self,
        level: usize,
        name: &str,
    ) -> Option<(CaptureSource, Ty, bool, bool)> {
        let c = &self.outer[level];
        if name == "this" {
            if !c.is_lambda {
                let class = c.this_class?;
                return Some((
                    CaptureSource::Local(LocalId(0)),
                    self.classes[class].ty,
                    false,
                    false,
                ));
            }
            if !c.lexical_this {
                return None;
            }
        } else {
            for scope in c.scopes.iter().rev() {
                if let Some(Binding::Local { id, mutable }) = scope.get(name) {
                    let l = &c.locals[id.0 as usize];
                    // Non-boxed locals are never reassigned, so capturing their
                    // currently narrowed value by copy is always sound.
                    let ty = if !l.boxed {
                        c.narrow
                            .get(&crate::narrow::NKey::Local(*id))
                            .copied()
                            .unwrap_or(l.ty)
                    } else {
                        l.ty
                    };
                    return Some((CaptureSource::Local(*id), ty, l.boxed, *mutable));
                }
                if scope.contains_key(name) {
                    return None;
                }
            }
            if let Some((n, ty)) = &c.self_name {
                if n == name {
                    let ty = ty.unwrap_or(Ty::Error);
                    // (A use from a nested closure: as a direct one, the
                    // return type guessed for it must be checked again.)
                    self.outer[level].self_used = true;
                    return Some((CaptureSource::Local(LocalId(0)), ty, false, false));
                }
            }
            if !c.is_lambda {
                return None;
            }
        }
        if let Some(i) = c.captures.iter().position(|x| x.name == name) {
            let x = &c.captures[i];
            let ty = if !x.boxed {
                c.narrow
                    .get(&crate::narrow::NKey::Capture(i as u32))
                    .copied()
                    .unwrap_or(x.ty)
            } else {
                x.ty
            };
            return Some((CaptureSource::Capture(i as u32), ty, x.boxed, x.mutable));
        }
        if level == 0 {
            return None;
        }
        let (src, ty, boxed, mutable) = self.capture_from(level - 1, name)?;
        let index = self.outer[level].captures.len() as u32;
        let facts = if self.outer[level].inherits_fields && !boxed {
            inherited_fields(&self.outer[level - 1], src, index)
        } else {
            Vec::new()
        };
        let c = &mut self.outer[level];
        c.narrow.extend(facts);
        c.captures.push(CaptureInfo {
            name: name.to_string(),
            source: src,
            ty,
            boxed,
            mutable,
        });
        Some((
            CaptureSource::Capture(c.captures.len() as u32 - 1),
            ty,
            boxed,
            mutable,
        ))
    }

    /// Reads a captured variable (applying any local narrowing inside the
    /// closure).
    pub(crate) fn read_capture(&mut self, ctx: &FnCtx, index: u32, span: Span) -> hir::Expr {
        let c = &ctx.captures[index as usize];
        let place = if c.boxed {
            Place::CaptureBox(index)
        } else {
            Place::Capture(index)
        };
        let e = mk(ExprKind::Load(place), c.ty, span);
        let boxed = c.boxed;
        let missing_ok = std::mem::take(&mut self.ident_missing_ok);
        match self.narrowed(ctx, &crate::narrow::NKey::Capture(index)) {
            // (A boxed variable other closures may assign is checked when
            // read, as a module variable is.)
            Some(t) if boxed => {
                if missing_ok {
                    e
                } else {
                    self.narrow_checked(e, t)
                }
            }
            Some(t) => self.narrow_expr(e, t),
            None => e,
        }
    }

    /// The place of a captured variable for assignment.
    pub(crate) fn capture_place(
        &mut self,
        ctx: &FnCtx,
        index: u32,
        id: &ast::Ident,
    ) -> Option<(Place, Ty)> {
        let c = &ctx.captures[index as usize];
        if !c.mutable {
            self.error(
                codes::ASSIGN_CONST,
                format!("cannot assign to `{}` because it is a constant", id.name),
                id.span,
            );
            return None;
        }
        if !c.boxed {
            self.error(
                codes::INVALID_TARGET,
                format!("cannot assign to captured variable `{}`", id.name),
                id.span,
            );
            return None;
        }
        Some((Place::CaptureBox(index), c.ty))
    }

    /// Checks an arrow function or function expression.
    pub(crate) fn check_lambda(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        expected: Option<Ty>,
    ) -> hir::Expr {
        // `F | null` (an optional parameter) types the lambda as `F`; so does
        // any union with exactly one function member (as in tsc, the
        // contextual signature comes from the function members), or with
        // one taking as many parameters as the lambda requires (tsc drops
        // the others: `(() => E) | ((v: () => T) => E)` for `(v) => ...`).
        let required = lam
            .params
            .iter()
            .filter(|p| !p.optional && p.default.is_none() && !p.rest)
            .count();
        let sig = expected.and_then(|t| {
            t.non_null().signature().or_else(|| {
                let members: Vec<Ty> = t
                    .members()
                    .into_iter()
                    .filter(|m| m.signature().is_some())
                    .collect();
                let one = |ms: Vec<Ty>| match ms.as_slice() {
                    [m] => m.signature(),
                    _ => None,
                };
                one(members.clone()).or_else(|| {
                    one(members
                        .into_iter()
                        .filter(|m| {
                            m.has_rest()
                                || m.signature().is_some_and(|(ps, _)| ps.len() >= required)
                        })
                        .collect())
                })
            })
        });
        // A lambda with fewer parameters where a function with a rest
        // parameter is expected (`setTimeout(() => f(), 10)` for
        // `(...args: unknown[]) => void`): it takes (and ignores) the rest.
        let rest_expected = expected.is_some_and(|t| {
            t.members()
                .into_iter()
                .filter(|m| m.signature().is_some())
                .any(Ty::has_rest)
        });
        if let (Some((ps, r)), true) = (&sig, rest_expected) {
            if !ps.is_empty() && lam.params.len() < ps.len() && !lam.params.iter().any(|p| p.rest) {
                // The fixed parameters, then the rest's elements for the
                // lambda's other parameters, then the rest itself.
                let fixed = ps.len() - 1;
                let rest_ty = ps[fixed];
                let elem = rest_ty.elem().unwrap_or(Ty::Unknown);
                let mut tys: Vec<Ty> = ps[..fixed].to_vec();
                for _ in fixed..lam.params.len() {
                    tys.push(Ty::union([elem, Ty::Undefined]));
                }
                let mut padded = lam.clone();
                for i in lam.params.len()..tys.len() {
                    padded.params.push(unused_param(i, lam.span, false));
                }
                padded.params.push(unused_param(tys.len(), lam.span, true));
                tys.push(rest_ty);
                return self.check_lambda_with(ctx, &padded, Some(tys), Some(*r));
            }
        }
        match sig {
            Some((ps, r)) => self.check_lambda_with(ctx, lam, Some(ps), Some(r)),
            None => self.check_lambda_with(ctx, lam, None, None),
        }
    }

    /// Checks a lambda with expected parameter types and, optionally, an
    /// expected return type.
    pub(crate) fn check_lambda_with(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        expected_params: Option<Vec<Ty>>,
        expected_ret: Option<Ty>,
    ) -> hir::Expr {
        // (A lambda's body widens its literals as usual.)
        if std::mem::take(&mut self.infer_literals) {
            let e = self.check_lambda_with(ctx, lam, expected_params, expected_ret);
            self.infer_literals = true;
            return e;
        }
        // A lambda may declare fewer parameters than its type has (as in
        // `xs.map((x) => ...)`): the others are unused.
        if let Some(ps) = &expected_params {
            if ps.len() > lam.params.len() && !lam.params.iter().any(|p| p.rest) {
                let mut padded = lam.clone();
                for i in lam.params.len()..ps.len() {
                    padded.params.push(ast::Param {
                        name: ast::Ident {
                            name: format!("#unused{i}"),
                            span: lam.span,
                        },
                        ty: None,
                        optional: false,
                        default: None,
                        rest: false,
                        pattern: None,
                        span: lam.span,
                    });
                }
                return self.check_lambda_with(ctx, &padded, expected_params, expected_ret);
            }
        }
        if let Some(ps) = &expected_params {
            if let Some(rewritten) = self.lambda_any_params(lam, ps, expected_ret) {
                return self.check_lambda_with(ctx, &rewritten, expected_params, expected_ret);
            }
        }
        if lam.is_async || lam.is_generator {
            return self.check_resumable_lambda(ctx, lam, expected_params, expected_ret);
        }
        let span = lam.span;
        let (params, defaults) = self.closure_param_types(&lam.params, expected_params.as_deref());
        let ret = match &lam.ret {
            Some(t) => Some(self.resolve_type(t)),
            None => expected_ret.filter(|_| {
                expected_params
                    .as_ref()
                    .is_some_and(|ps| ps.len() == params.len())
            }),
        };
        if lam.ret.is_none() && ret == Some(Ty::Void) {
            self.contextual_void.insert(lam.span);
        }
        let (body_stmts, body_expr): (ast::Stmts, Option<&ast::Expr>) = match &lam.body {
            ast::LambdaBody::Block(b) => (b.stmts.clone(), None),
            ast::LambdaBody::Expr(e) => (ast::Stmts::default(), Some(e)),
        };
        let boxed = match body_expr {
            Some(e) => boxed_names_expr(e),
            None => boxed_names(&lam.params, &body_stmts),
        };
        let rest = lam.params.last().is_some_and(|p| p.rest);
        let self_name = lam.name.as_ref().map(|n| {
            (
                n.name.clone(),
                ret.map(|r| Ty::func_rest(params.clone(), r, rest)),
            )
        });
        self.check_closure_body(
            ctx,
            ClosureSpec {
                name: lam
                    .name
                    .as_ref()
                    .map(|n| n.name.clone())
                    .unwrap_or("<lambda>".into()),
                params: &lam.params,
                param_tys: params,
                defaults,
                ret,
                stmts: &body_stmts,
                expr: body_expr,
                boxed,
                self_name,
                lexical_this: lam.is_arrow,
                resumable: None,
                span,
            },
        )
    }

    /// `lam` where its type gives `any` for a parameter it declares of a
    /// type an `any` value can be checked as (`xs.map((x: number) => …)`
    /// with `xs: any[]`, as TypeScript allows): the parameter taken as
    /// `any` and converted, checked, at the body's start (`let x: number =
    /// #any0`). `None` when it declares none such.
    fn lambda_any_params(
        &mut self,
        lam: &ast::Lambda,
        expected: &[Ty],
        expected_ret: Option<Ty>,
    ) -> Option<ast::Lambda> {
        let any = |i: usize| expected.get(i) == Some(&Ty::Any);
        if !(0..lam.params.len()).any(|i| any(i) && lam.params[i].ty.is_some()) {
            return None;
        }
        let mut out = lam.clone();
        let mut lets = Vec::new();
        for (i, p) in lam.params.iter().enumerate() {
            let Some(texpr) = &p.ty else { continue };
            if expected.get(i) != Some(&Ty::Any)
                || p.pattern.is_some()
                || p.default.is_some()
                || p.rest
                || p.optional
            {
                continue;
            }
            let (t, d) = self.speculate(|c| c.resolve_type(texpr));
            if d.has_errors() || t.is_dynamic() || !self.castable(t) {
                continue;
            }
            let hidden = ast::Ident {
                name: format!("#any{i}"),
                span: p.span,
            };
            out.params[i].name = hidden.clone();
            out.params[i].ty = None;
            lets.push(ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: ast::LetKind::Let,
                    name: p.name.clone(),
                    ty: Some(texpr.clone()),
                    init: Some(ast::Expr {
                        kind: ast::ExprKind::Ident(hidden),
                        span: p.span,
                    }),
                },
                span: p.span,
            });
        }
        if lets.is_empty() {
            return None;
        }
        out.body = match &lam.body {
            ast::LambdaBody::Block(b) => {
                lets.extend(b.stmts.iter().cloned());
                ast::LambdaBody::Block(ast::Block {
                    stmts: lets.into(),
                    span: b.span,
                })
            }
            ast::LambdaBody::Expr(e) => {
                let span = e.span;
                let kind = if expected_ret == Some(Ty::Void) {
                    ast::StmtKind::Expr((**e).clone())
                } else {
                    ast::StmtKind::Return(Some((**e).clone()))
                };
                lets.push(ast::Stmt { kind, span });
                ast::LambdaBody::Block(ast::Block {
                    stmts: lets.into(),
                    span,
                })
            }
        };
        Some(out)
    }

    /// A nested function declaration: `const name = function name(...)`.
    pub(crate) fn check_nested_fn(
        &mut self,
        ctx: &mut FnCtx,
        f: &ast::FnDecl,
        out: &mut Vec<hir::Stmt>,
    ) {
        if f.is_async || f.generator {
            // As a named async / generator function expression.
            let lam = ast::Lambda {
                name: Some(f.name.clone()),
                params: f.params.clone(),
                ret: f.ret.clone(),
                body: ast::LambdaBody::Block(f.body.clone()),
                is_arrow: false,
                is_async: f.is_async,
                is_generator: f.generator,
                span: f.span,
            };
            let closure = self.check_lambda(ctx, &lam, None);
            let local = ctx.add_local(&f.name.name, closure.ty);
            self.declare_local(
                ctx,
                &f.name,
                Binding::Local {
                    id: local,
                    mutable: false,
                },
            );
            out.push(hir::Stmt::Let {
                local,
                init: closure,
            });
            return;
        }
        let mut params = Vec::new();
        let overloads = if !f.overloads.is_empty() {
            Some(self.resolve_overloads(&f.overloads))
        } else {
            None
        };
        let (tys, defaults) = self.closure_param_types(&f.params, None);
        params.extend(tys);
        let rest = f.params.last().is_some_and(|p| p.rest);
        let ret = f.ret.as_ref().map(|t| self.resolve_type(t));
        let boxed = boxed_names(&f.params, &f.body.stmts);
        let closure = self.check_closure_body(
            ctx,
            ClosureSpec {
                name: f.name.name.clone(),
                params: &f.params,
                param_tys: params.clone(),
                defaults,
                ret,
                stmts: &f.body.stmts,
                expr: None,
                boxed,
                self_name: Some((
                    f.name.name.clone(),
                    ret.map(|r| Ty::func_rest(params, r, rest)),
                )),
                lexical_this: false,
                resumable: None,
                span: f.span,
            },
        );
        let local = ctx.add_local(&f.name.name, closure.ty);
        if let Some(sigs) = overloads {
            ctx.local_overloads.insert(local, sigs);
        }
        self.declare_local(
            ctx,
            &f.name,
            Binding::Local {
                id: local,
                mutable: false,
            },
        );
        out.push(hir::Stmt::Let {
            local,
            init: closure,
        });
    }

    fn check_closure_body(&mut self, ctx: &mut FnCtx, spec: ClosureSpec<'_>) -> hir::Expr {
        trace_span(spec.span, ctx.probing, self.spec_depth);
        let mut ret_mode = match spec.ret {
            Some(t) => RetMode::Known(t),
            None => RetMode::Infer(None),
        };
        let before = self.diags.len();
        // A closure without a return type that refers to itself: its calls
        // have type `never` on a first pass, which infers the return type.
        let rest = spec.params.last().is_some_and(|p| p.rest);
        let mut self_name = spec.self_name.clone();
        let mut guessing = false;
        if let (Some((n, None)), None) = (&spec.self_name, spec.ret) {
            self_name = Some((
                n.clone(),
                Some(Ty::func_rest(spec.param_tys.clone(), Ty::Never, rest)),
            ));
            guessing = true;
        }
        let (child, params, body, ret) = loop {
            let mut child = FnCtx::new(ret_mode, false, self.globals.len());
            child.boxed_names = spec.boxed.clone();
            child.closure_assigned = match spec.expr {
                Some(e) => closure_assigned_expr(e),
                None => closure_assigned(spec.stmts),
            };
            child.assigned_names = match spec.expr {
                Some(_) => None,
                None => Some(crate::narrow::assigned_paths(spec.stmts).0),
            };
            child.is_lambda = true;
            child.inherits_fields = self.module.narrowing_fns.contains(&spec.span);
            child.void_from_context = self.contextual_void.contains(&spec.span);
            child.lexical_this = spec.lexical_this;
            child.class_scope = ctx.class_scope;
            child.this_class = if spec.lexical_this {
                ctx.this_class
            } else {
                None
            };
            child.self_name = self_name.clone();
            // Inherit narrowing facts for immutable (`const`) globals.
            for (k, &v) in &ctx.narrow {
                if let crate::narrow::NKey::Global(g) = k {
                    let is_const = self
                        .module_scope
                        .values()
                        .any(|b| matches!(b, Binding::Global { id, mutable: false } if id == g));
                    if is_const {
                        child.narrow.insert(k.clone(), v);
                    }
                }
            }
            // Local 0 is the closure object itself; its type is fixed below.
            child.add_local("<closure>", Ty::Error);
            let mut params = vec![LocalId(0)];
            for (i, (p, &ty)) in spec.params.iter().zip(&spec.param_tys).enumerate() {
                // A parameter with a default value is received under a
                // hidden name and declared in the body (below).
                let name = match spec.defaults.get(i) {
                    Some(Some(_)) => ast::Ident {
                        name: format!("#default{i}"),
                        span: p.name.span,
                    },
                    _ => p.name.clone(),
                };
                let local = child.add_local(&name.name, ty);
                params.push(local);
                self.declare_local(
                    &mut child,
                    &name,
                    Binding::Local {
                        id: local,
                        mutable: true,
                    },
                );
            }
            child.scopes.push(HashMap::default());
            child.var_scope = child.scopes.len() - 1;

            let parent = std::mem::replace(ctx, child);
            self.outer.push(parent);
            let mut body = Vec::new();
            if let Some(r) = spec.resumable {
                self.begin_resumable(
                    ctx,
                    r.mode,
                    r.yield_ty,
                    r.next_ty,
                    r.declared.unwrap_or(Ty::Error),
                );
            }
            self.param_defaults(ctx, spec.params, &spec.defaults, &mut body);
            self.param_patterns(ctx, spec.params, &mut body);
            if let Some(e) = spec.expr {
                // `x => expr` returns the expression.
                let v = match spec.ret {
                    Some(Ty::Void) => {
                        let v = self.check_expr(ctx, e, None);
                        body.push(hir::Stmt::Expr(v));
                        None
                    }
                    Some(t) => Some(self.check_expr_coerce(ctx, e, t)),
                    None => {
                        // An array literal of the length of the tuple the
                        // enclosing call's parameter has (see
                        // `infer_call_inner`): a tuple of its elements' types.
                        let hint = self.tuple_ret_hint.take();
                        let tuple = match (&e.kind, hint) {
                            (ast::ExprKind::Array(items), Some(n))
                                if items.len() == n
                                    && !items
                                        .iter()
                                        .any(|x| matches!(x.kind, ast::ExprKind::Spread(_))) =>
                            {
                                let (tys, d) = self.speculate(|c| -> Vec<Ty> {
                                    items
                                        .iter()
                                        .map(|x| c.check_expr(ctx, x, None).ty.widened())
                                        .collect()
                                });
                                (!d.has_errors() && !tys.contains(&Ty::Error)).then(|| {
                                    let t = crate::typeops::tuple_type(tys);
                                    self.check_tuple_literal(ctx, items, Some(t), e.span)
                                })
                            }
                            _ => None,
                        };
                        // (A union of literals is the result type, as for
                        // `return`.)
                        self.keep_literal_unions = true;
                        let v = match tuple {
                            Some(v) => v,
                            None => self.check_expr(ctx, e, None),
                        };
                        if v.ty == Ty::Void {
                            body.push(hir::Stmt::Expr(v));
                            None
                        } else {
                            Some(v)
                        }
                    }
                };
                if let Some(v) = &v {
                    ctx.ret = RetMode::Known(v.ty);
                }
                body.push(hir::Stmt::Return(v));
            } else {
                self.check_stmts(ctx, spec.stmts, &mut body);
            }
            let child = std::mem::replace(ctx, self.outer.pop().expect("parent context"));
            match self.finish_ret(&child, &mut body, &spec.name, spec.span) {
                Ok(_)
                    if guessing
                        && child.self_used
                        && spec
                            .resumable
                            .is_some_and(|r| r.mode == crate::generator::Mode::Async) =>
                {
                    // As in TypeScript (TS7023).
                    self.drop_diags(before, Some(spec.span));
                    self.error(
                        codes::NEEDS_RETURN_TYPE,
                        format!(
                            "async function `{}` needs an explicit return type: it calls itself",
                            spec.name
                        ),
                        spec.span,
                    );
                    return error_expr(spec.span);
                }
                Ok(ret) if guessing && child.self_used => {
                    guessing = false;
                    self.drop_diags(before, Some(spec.span));
                    let ret = if ret == Ty::Never {
                        self.error(
                            codes::NEEDS_RETURN_TYPE,
                            format!(
                                "function `{}` needs an explicit return type: every `return` calls it recursively",
                                spec.name
                            ),
                            spec.span,
                        );
                        Ty::Error
                    } else {
                        ret
                    };
                    ret_mode = RetMode::Known(ret);
                    let n = self_name.as_ref().map(|s| s.0.clone()).unwrap_or_default();
                    self_name = Some((n, Some(Ty::func_rest(spec.param_tys.clone(), ret, rest))));
                }
                Ok(ret) => break (child, params, body, ret),
                Err(ret) => {
                    // Check again with the widened type.
                    self.drop_diags(before, Some(spec.span));
                    ret_mode = RetMode::Known(ret);
                }
            }
        };
        let captures: Vec<hir::Capture> = child
            .captures
            .iter()
            .map(|c| hir::Capture {
                ty: c.ty,
                boxed: c.boxed,
            })
            .collect();
        let (child, ret, function) = if let Some(r) = spec.resumable {
            // The state machine (see `generator`), built in the closure's
            // context.
            let (ret_ty, outer_ret) = match r.mode {
                crate::generator::Mode::Async => {
                    let elem = if ret == Ty::Void { Ty::Undefined } else { ret };
                    (elem, self.promise_of(elem, spec.span))
                }
                crate::generator::Mode::Gen | crate::generator::Mode::AsyncGen => {
                    let ret_ty = if ret == Ty::Void { Ty::Undefined } else { ret };
                    (ret_ty, r.declared.expect("declared generator type"))
                }
            };
            if outer_ret == Ty::Error || self.has_errors_since(before) {
                return error_expr(spec.span);
            }
            let mut child = child;
            child.locals[0].ty = Ty::func_rest(spec.param_tys.clone(), outer_ret, rest);
            let parent = std::mem::replace(ctx, child);
            self.outer.push(parent);
            let f = hir::Function {
                name: spec.name.clone(),
                params,
                ret: outer_ret,
                locals: Vec::new(),
                body,
                span: spec.span,
                captures: Some(captures),
            };
            let outer = self.end_resumable(ctx, ret_ty, f);
            let child = std::mem::replace(ctx, self.outer.pop().expect("parent context"));
            let Some(outer) = outer else {
                return error_expr(spec.span);
            };
            (child, outer_ret, outer)
        } else {
            let mut locals = child.locals.clone();
            locals[0].ty = Ty::func_rest(spec.param_tys.clone(), ret, rest);
            let f = hir::Function {
                name: spec.name.clone(),
                params,
                ret,
                locals,
                body,
                span: spec.span,
                captures: Some(captures),
            };
            (child, ret, f)
        };
        // (A parameter without a type, reported (or tried speculatively, its
        // result unused): the function is not compiled. Likewise a variable
        // it captures from such a function: `(task) => run(() => task())`
        // tried while inferring the call's type arguments.)
        let function = if spec.param_tys.contains(&Ty::Error)
            || child.captures.iter().any(|c| c.ty == Ty::Error)
        {
            None
        } else {
            Some(function)
        };
        let fty = Ty::func_rest(spec.param_tys.clone(), ret, rest);
        let func = FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: spec.name.clone(),
            params: spec.param_tys.clone(),
            ret: Some(ret),
            hir: function,
            this_class: None,
            class_scope: ctx.class_scope,
        });
        // Values to store in the closure, evaluated in the enclosing code.
        let mut values = Vec::new();
        for c in &child.captures {
            values.push(match c.source {
                CaptureSource::Local(l) => {
                    if c.boxed {
                        mk(ExprKind::BoxOf(l), c.ty, spec.span)
                    } else {
                        let declared = ctx.locals[l.0 as usize].ty;
                        let load = mk(ExprKind::Load(Place::Local(l)), declared, spec.span);
                        self.narrow_expr(load, c.ty)
                    }
                }
                CaptureSource::Capture(i) => {
                    if c.boxed {
                        mk(ExprKind::CaptureBoxOf(i), c.ty, spec.span)
                    } else {
                        let declared = ctx.captures[i as usize].ty;
                        let load = mk(ExprKind::Load(Place::Capture(i)), declared, spec.span);
                        self.narrow_expr(load, c.ty)
                    }
                }
            });
        }
        mk(
            ExprKind::Closure {
                func,
                captures: values,
            },
            fty,
            spec.span,
        )
    }

    /// A top-level function or host function used as a value: a closure
    /// of a small adapter that forwards its arguments.
    pub(crate) fn function_value(&mut self, target: Binding, span: Span) -> hir::Expr {
        let key = match target {
            Binding::Func(f) => (0u8, f.0),
            Binding::Host(h) if self.hosts[h.0 as usize].kind == hir::HostKind::AsyncFunction => {
                self.error(
                    codes::NOT_IMPLEMENTED,
                    "using an async host function as a value is not supported yet",
                    span,
                );
                return error_expr(span);
            }
            Binding::Host(h) => (1u8, h.0),
            _ => return error_expr(span),
        };
        let (params, ret) = match target {
            Binding::Func(f) => {
                if self.funcs[f.0 as usize].ret.is_none() {
                    self.ensure_checked(f, Some(span));
                }
                let info = &self.funcs[f.0 as usize];
                (info.params.clone(), info.ret.unwrap_or(Ty::Error))
            }
            Binding::Host(h) => {
                let sig = &self.hosts[h.0 as usize];
                (sig.params.clone(), sig.ret)
            }
            _ => unreachable!(),
        };
        // A function with a rest parameter keeps it (its last parameter is
        // the array of the rest arguments).
        let rest = match target {
            Binding::Func(f) => {
                let decls = self.param_decls(f);
                decls.len() == params.len() && decls.last().is_some_and(|p| p.rest)
            }
            _ => false,
        };
        let fty = Ty::func_rest(params.clone(), ret, rest);
        if let Some(&w) = self.adapters.get(&key) {
            return mk(
                ExprKind::Closure {
                    func: w,
                    captures: Vec::new(),
                },
                fty,
                span,
            );
        }
        let mut locals = vec![hir::Local {
            name: "<closure>".into(),
            ty: fty,
            boxed: false,
        }];
        let mut args = Vec::new();
        for (i, &ty) in params.iter().enumerate() {
            locals.push(hir::Local {
                name: format!("<arg{i}>"),
                ty,
                boxed: false,
            });
            args.push(mk(
                ExprKind::Load(Place::Local(LocalId(i as u32 + 1))),
                ty,
                span,
            ));
        }
        let call = match target {
            Binding::Func(func) => mk(ExprKind::Call { func, args }, ret, span),
            Binding::Host(host) => mk(ExprKind::CallHost { host, args }, ret, span),
            _ => unreachable!(),
        };
        let body = crate::return_call(call, ret);
        let name = format!(
            "<value of {}>",
            match target {
                Binding::Func(f) => self.funcs[f.0 as usize].name.clone(),
                Binding::Host(h) => self.hosts[h.0 as usize].name.clone(),
                _ => unreachable!(),
            }
        );
        let w = FuncId(self.funcs.len() as u32);
        self.push_synth_func(crate::SynthFunc {
            name: name.clone(),
            params,
            ret: Some(ret),
            hir: Some(hir::Function {
                name,
                params: (0..locals.len() as u32).map(LocalId).collect(),
                ret,
                locals,
                body,
                span,
                captures: Some(Vec::new()),
            }),
            this_class: None,
            class_scope: None,
        });
        self.adapters.insert(key, w);
        mk(
            ExprKind::Closure {
                func: w,
                captures: Vec::new(),
            },
            fty,
            span,
        )
    }

    /// An async arrow function, async function expression, generator
    /// expression, or async generator expression.
    fn check_resumable_lambda(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        expected_params: Option<Vec<Ty>>,
        expected_ret: Option<Ty>,
    ) -> hir::Expr {
        use crate::generator::Mode;
        let span = lam.span;
        let mode = match (lam.is_generator, lam.is_async) {
            (true, true) => Mode::AsyncGen,
            (true, false) => Mode::Gen,
            (false, true) => Mode::Async,
            (false, false) => unreachable!("resumable lambda"),
        };
        let (param_tys, defaults) =
            self.closure_param_types(&lam.params, expected_params.as_deref());
        let (declared, body_ret, yield_ty, next_ty) = match mode {
            Mode::Async => {
                let declared = match &lam.ret {
                    Some(t) => Some(self.resolve_type(t)),
                    // (Of an expected `Promise<T> | U`, the promise.)
                    None => expected_ret.and_then(|t| {
                        t.members()
                            .into_iter()
                            .find(|m| self.promise_elem(*m).is_some())
                    }),
                };
                let declared_elem = match declared {
                    Some(Ty::Error) => return error_expr(span),
                    Some(t) => match self.promise_elem(t) {
                        Some(e) => Some(e),
                        None => {
                            self.error(
                                codes::TYPE_MISMATCH,
                                format!(
                                    "the return type of an async function must be `Promise<T>`, \
                                     not `{t}`"
                                ),
                                span,
                            );
                            return error_expr(span);
                        }
                    },
                    None => None,
                };
                (
                    declared,
                    declared_elem.map(|e| if e == Ty::Undefined { Ty::Void } else { e }),
                    Ty::Error,
                    Ty::Undefined,
                )
            }
            Mode::Gen => {
                let declared = match &lam.ret {
                    Some(t) => Some(self.resolve_type(t)),
                    None => expected_ret.filter(|t| self.generator_args(*t).is_some()),
                };
                let Some(t) = declared else {
                    self.diags.push(
                        Diagnostic::error(
                            codes::IMPLICIT_ANY,
                            "a generator function needs a return type annotation",
                        )
                        .with_span(span)
                        .with_help(
                            "write the type of the values it yields, e.g. `: Generator<number>`",
                        ),
                    );
                    return error_expr(span);
                };
                if t == Ty::Error {
                    return error_expr(span);
                }
                let Some((y, r, n)) = self.generator_args(t) else {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "the return type of a generator function must be `Generator<T>`, not \
                             `{t}`"
                        ),
                        span,
                    );
                    return error_expr(span);
                };
                (Some(t), Some(r), y, n)
            }
            Mode::AsyncGen => {
                let declared = match &lam.ret {
                    Some(t) => Some(self.resolve_type(t)),
                    None => expected_ret.filter(|t| self.async_generator_args(*t).is_some()),
                };
                let Some(t) = declared else {
                    self.diags.push(
                        Diagnostic::error(
                            codes::IMPLICIT_ANY,
                            "an `async` generator function needs a return type annotation",
                        )
                        .with_span(span)
                        .with_help(
                            "write the type of the values it yields, e.g. `: \
                             AsyncGenerator<number>`",
                        ),
                    );
                    return error_expr(span);
                };
                if t == Ty::Error {
                    return error_expr(span);
                }
                let Some((y, r, n)) = self.async_generator_args(t) else {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "the return type of an `async` generator function must be \
                             `AsyncGenerator<T>`, not `{t}`"
                        ),
                        span,
                    );
                    return error_expr(span);
                };
                (Some(t), Some(r), y, n)
            }
        };
        let body: ast::Stmts = match &lam.body {
            ast::LambdaBody::Block(b) => b.stmts.clone(),
            ast::LambdaBody::Expr(e) => vec![ast::Stmt {
                kind: ast::StmtKind::Return(Some((**e).clone())),
                span: e.span,
            }]
            .into(),
        };
        let default_name = match mode {
            Mode::Async => "<async lambda>",
            Mode::Gen => "<generator>",
            Mode::AsyncGen => "<async generator>",
        };
        let name = lam
            .name
            .as_ref()
            .map(|n| n.name.clone())
            .unwrap_or(default_name.into());
        let rest = lam.params.last().is_some_and(|p| p.rest);
        self.check_closure_body(
            ctx,
            ClosureSpec {
                name,
                params: &lam.params,
                param_tys: param_tys.clone(),
                defaults,
                ret: body_ret,
                stmts: &body,
                expr: None,
                boxed: boxed_names(&lam.params, &body),
                self_name: lam.name.as_ref().map(|n| {
                    (
                        n.name.clone(),
                        declared.map(|r| Ty::func_rest(param_tys.clone(), r, rest)),
                    )
                }),
                lexical_this: lam.is_arrow,
                resumable: Some(ClosureResumable {
                    mode,
                    yield_ty,
                    next_ty,
                    declared,
                }),
                span,
            },
        )
    }

    /// The parameter types of a closure as seen by callers, and for
    /// parameters with a default value, the type inside the closure: the
    /// declared type, the expected one (from the context) or that of the
    /// default value. A parameter with a default value accepts `undefined`
    /// (an omitted argument).
    pub(crate) fn closure_param_types(
        &mut self,
        params: &[ast::Param],
        expected: Option<&[Ty]>,
    ) -> (Vec<Ty>, Vec<Option<Ty>>) {
        let mut tys = Vec::new();
        let mut defaults = Vec::new();
        for (i, p) in params.iter().enumerate() {
            let exp = expected.and_then(|ps| ps.get(i)).copied();
            let ty = match &p.ty {
                Some(t) => {
                    let ty = self.param_type_of(p, t);
                    if p.rest
                        && ty != Ty::Error
                        && ty.elem().is_none()
                        && crate::typeops::tuple_elems(ty).is_none()
                    {
                        self.error(
                            codes::TYPE_MISMATCH,
                            format!(
                                "a rest parameter must have an array or tuple type, not `{ty}`"
                            ),
                            p.span,
                        );
                    }
                    ty
                }
                None => match exp {
                    Some(t) if p.default.is_some() => t.without(Ty::Undefined),
                    Some(t) => t,
                    None if p.default.is_some() => self.declared_param_type(p, &params[..i], &tys),
                    None => {
                        self.implicit_any(p);
                        Ty::Error
                    }
                },
            };
            if p.default.is_some() && ty != Ty::Error {
                defaults.push(Some(ty));
                tys.push(Ty::union([ty, Ty::Undefined]));
            } else {
                defaults.push(None);
                tys.push(ty);
            }
        }
        (tys, defaults)
    }

    /// Declares the parameters with default values at the start of a
    /// closure body: `let p: T = #default === undefined ? value : #default`.
    pub(crate) fn param_defaults(
        &mut self,
        ctx: &mut FnCtx,
        params: &[ast::Param],
        defaults: &[Option<Ty>],
        out: &mut Vec<hir::Stmt>,
    ) {
        for (i, (p, d)) in params.iter().zip(defaults).enumerate() {
            let (Some(ty), Some(value)) = (d, &p.default) else {
                continue;
            };
            let span = p.span;
            let hidden = name_expr(&format!("#default{i}"), span);
            let ex = |kind| ast::Expr { kind, span };
            let init = ex(ast::ExprKind::Cond {
                cond: Box::new(ex(ast::ExprKind::Binary {
                    op: ast::BinaryOp::Eq,
                    lhs: Box::new(hidden.clone()),
                    rhs: Box::new(name_expr("undefined", span)),
                })),
                then: Box::new(value.clone()),
                else_: Box::new(hidden),
            });
            let stmt = ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: ast::LetKind::Let,
                    name: p.name.clone(),
                    ty: Some(ast::TypeExpr::Internal(ty.to_raw(), span)),
                    init: Some(init),
                },
                span,
            };
            self.check_stmt(ctx, &stmt, out);
        }
    }

    /// The function of a function with properties (its `#call` member, see
    /// [`ast::CALL_MEMBER`]).
    pub(crate) fn call_member(&mut self, obj: hir::Expr) -> Option<hir::Expr> {
        let span = obj.span;
        if let Some(class) = self.class_index(obj.ty.non_null()) {
            let (fi, f) = self.classes[class].field(ast::CALL_MEMBER)?;
            let ty = f.ty;
            return Some(mk(
                ExprKind::Load(hir::Place::Field {
                    object: Box::new(obj),
                    class: hir::ClassId(class as u32),
                    field: fi as u32,
                }),
                ty,
                span,
            ));
        }
        let members = self.members_of(obj.ty)?;
        if !members.fields.iter().any(|f| f.0 == ast::CALL_MEMBER) {
            return None;
        }
        let name = ast::Ident {
            name: ast::CALL_MEMBER.into(),
            span,
        };
        self.iface_field_read(obj, &name, span)
    }

    /// Calls a value of function type.
    pub(crate) fn call_value(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        if callee.ty == Ty::Any {
            // A call of an `any` value: the function's parameters checked
            // at run time (P2002).
            self.perf(
                codes::PERF_ANY_CALL,
                "`any` value called at run time".into(),
                span,
                "give the value a type",
            );
            let mut all = vec![callee];
            all.extend(self.any_args(ctx, args));
            return self.any_prim(hir::InstPrim::ReflectApply, all, span);
        }
        if callee.ty.is_dynamic() {
            return self.report_uncallable(ctx, callee, args, span);
        }
        let Some((params, ret)) = callee.ty.signature() else {
            if let Some(f) = self.call_member(callee.clone()) {
                return self.call_value(ctx, f, args, span);
            }
            if callee.ty != Ty::Error {
                self.diags.push(
                    Diagnostic::error(
                        codes::NOT_CALLABLE,
                        format!("a value of type `{}` is not callable", callee.ty),
                    )
                    .with_span(callee.span),
                );
            }
            let quiet = callee.ty == Ty::Error;
            self.error_args += quiet as u32;
            for a in args {
                self.check_expr(ctx, a, None);
            }
            self.error_args -= quiet as u32;
            return error_expr(span);
        };
        let args = if callee.ty.has_rest() && !params.is_empty() {
            // The arguments after the fixed ones are packed into an array
            // (a single spread argument is passed as it is).
            let fixed = params.len() - 1;
            let split = args.len().min(fixed);
            let mut out =
                self.check_args(ctx, "the function", &params[..fixed], &args[..split], span);
            out.push(self.rest_array(ctx, &args[split..], params[fixed], span));
            out
        } else {
            self.check_args(ctx, "the function", &params, args, span)
        };
        let text = self.callee_text(ctx, &callee);
        let callee = crate::expr::deref(callee, hir::Access::Call(text));
        mk(
            ExprKind::CallClosure {
                callee: Box::new(callee),
                args,
            },
            ret,
            span,
        )
    }

    /// The source text of a called function value, as JavaScript's "is not
    /// a function" message shows it: `f`, `o.f`, `this.f`, otherwise
    /// `(intermediate value)`.
    fn callee_text(&mut self, ctx: &FnCtx, e: &hir::Expr) -> String {
        let name = match &e.kind {
            ExprKind::Load(Place::Local(l)) => ctx.locals[l.0 as usize].name.clone(),
            ExprKind::Load(Place::Global(g)) => self.globals[g.0 as usize].name.clone(),
            ExprKind::Load(Place::Capture(i) | Place::CaptureBox(i)) => ctx
                .captures
                .get(*i as usize)
                .map_or_else(String::new, |c| c.name.clone()),
            ExprKind::Load(Place::Field {
                object,
                class,
                field,
            }) => format!(
                "{}.{}",
                self.callee_text(ctx, object),
                self.classes[class.0 as usize].fields[*field as usize].name
            ),
            ExprKind::Load(Place::IfaceField { object, member, .. }) => {
                let field = self
                    .members_of(object.ty)
                    .and_then(|m| m.fields.get(*member as usize).map(|f| f.0.clone()));
                match field {
                    Some(f) => format!("{}.{f}", self.callee_text(ctx, object)),
                    None => String::new(),
                }
            }
            ExprKind::Load(Place::Elem { array, index }) => {
                let index = match &index.kind {
                    ExprKind::Const(hir::Const::I32(n)) => n.to_string(),
                    ExprKind::Const(hir::Const::F64(n)) if n.fract() == 0.0 => {
                        (*n as i64).to_string()
                    }
                    _ => self.callee_text(ctx, index),
                };
                format!("{}[{index}]", self.callee_text(ctx, array))
            }
            ExprKind::Deref { expr, .. } | ExprKind::NonNull(expr) | ExprKind::Convert(expr) => {
                return self.callee_text(ctx, expr);
            }
            _ => String::new(),
        };
        if name.is_empty() || name.starts_with('<') || name.starts_with('#') {
            "(intermediate value)".into()
        } else {
            name
        }
    }
}

#[derive(Clone, Copy)]
struct ClosureResumable {
    mode: crate::generator::Mode,
    yield_ty: Ty,
    next_ty: Ty,
    declared: Option<Ty>,
}

struct ClosureSpec<'a> {
    name: String,
    params: &'a [ast::Param],
    /// The parameter types seen by callers.
    param_tys: Vec<Ty>,
    /// For parameters with a default value: the type inside the function
    /// (the caller's type without the `undefined` of an omitted argument).
    defaults: Vec<Option<Ty>>,
    ret: Option<Ty>,
    stmts: &'a [ast::Stmt],
    expr: Option<&'a ast::Expr>,
    boxed: HashSet<String>,
    self_name: Option<(String, Option<Ty>)>,
    lexical_this: bool,
    /// An async, generator, or async generator closure.
    resumable: Option<ClosureResumable>,
    span: Span,
}

/// A parameter added to a lambda that declares fewer than its type has.
fn unused_param(i: usize, span: Span, rest: bool) -> ast::Param {
    ast::Param {
        name: ast::Ident {
            name: format!("#unused{i}"),
            span,
        },
        ty: None,
        optional: false,
        default: None,
        rest,
        pattern: None,
        span,
    }
}

/// The narrowed property paths of `source` in `parent` (`x.a.b`), as those
/// of capture `index` of a function that keeps them (see
/// `FnCtx::inherits_fields`).
fn inherited_fields(
    parent: &FnCtx,
    source: CaptureSource,
    index: u32,
) -> Vec<(crate::narrow::NKey, Ty)> {
    use crate::narrow::{Base, NKey};
    let base = match source {
        CaptureSource::Local(id) => Base::Local(id),
        CaptureSource::Capture(i) => Base::Capture(i),
    };
    parent
        .narrow
        .iter()
        .filter_map(|(k, &t)| match k {
            NKey::Field(b, path) if *b == base => {
                Some((NKey::Field(Base::Capture(index), path.clone()), t))
            }
            _ => None,
        })
        .collect()
}

/// `TSL_TRACE_SPAN=<file id>:<start>`: prints how the checker came to
/// check the closure at that place, each time (a diagnostic tool, for
/// closures checked more often than their instances need).
fn trace_span(span: Span, probing: bool, spec_depth: u32) {
    thread_local!(static AT: Option<(u32, u32)> = std::env::var("TSL_TRACE_SPAN").ok().and_then(|v| {
        let (f, s) = v.split_once(':')?;
        Some((f.parse().ok()?, s.parse().ok()?))
    }));
    thread_local!(static SEEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    if AT.with(|at| *at != Some((span.file.0, span.start))) {
        return;
    }
    if SEEN.with(|n| n.replace(n.get() + 1)) >= 60 {
        return;
    }
    let trace = std::backtrace::Backtrace::force_capture().to_string();
    let frames: Vec<&str> = trace
        .lines()
        .map(str::trim)
        .filter(|l| l.contains("tsl_types::") && !l.starts_with("at "))
        .map(|l| l.split_once("tsl_types::").map_or(l, |(_, f)| f))
        .filter(|f| !f.contains("trace_span") && !f.contains("{{closure}}"))
        .collect();
    eprintln!(
        "trace {span:?} probing={probing} speculating={spec_depth}: {}",
        frames.join(" < ")
    );
}
