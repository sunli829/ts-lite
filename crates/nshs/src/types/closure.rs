//! Closures: arrow functions, function expressions, nested function
//! declarations, function values and captured variables.
//!
//! A closure captures each outer variable it uses. Variables that are
//! assigned anywhere and referenced from a nested function are *boxed*
//! (stored in a heap box that the closures share); all others are copied
//! into the closure when it is created. Which names are boxed is decided
//! by a conservative syntactic analysis of the function body.

use std::{cell::OnceCell, ops::Range, rc::Rc};

use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{written_name, LOCAL_NS},
        Diagnostic, Span,
    },
    hir::{self as hir, ExprKind, LocalId, Place, Ty},
    syntax::{
        ast,
        visit::{self, VisitMut},
    },
    types::{
        classval::short_class_name,
        destructure::name_expr,
        fn_value::UNUSED,
        hir_build::{error_expr, mk},
        narrow::NKey,
        signature::may_be_undefined,
        synth::{return_call, Params, SynthFunc},
        Binding, Checker, FnCtx, RetMode,
    },
};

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

/// Names that must be boxed in a function: assigned somewhere and
/// referenced from a nested function.
///
/// Parameters are covered as well: they are boxed when their name is
/// assigned in the body and referenced from a nested function.
pub(crate) fn boxed_names(params: &[ast::Param], body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker::of_function(params);
    w.stmts(body);
    w.boxed()
}

fn owned(names: HashSet<&str>) -> HashSet<String> {
    names.into_iter().map(str::to_string).collect()
}

/// The assignments of a function's variables.
#[derive(Default, Clone)]
pub(crate) struct Assigned {
    /// Names a nested function assigns (a variable read by closures alone
    /// keeps the narrowing of the function it belongs to).
    by_closures: HashSet<String>,
    /// Where each name is assigned last, at the end of the loop for one in a
    /// loop: a function made after that sees the variable as it is then.
    last: HashMap<String, u32>,
    /// The statements of the function, for `loops`.
    body: Option<ast::Stmts>,
    /// Its outermost loops, found when one is asked for.
    loops: OnceCell<Rc<[Loop]>>,
}

impl Assigned {
    pub fn by_closure(&self, name: &str) -> bool {
        self.by_closures.contains(name)
    }

    fn after(&self, name: &str, position: u32) -> bool {
        self.by_closure(name)
            || (self.last.get(name))
                .is_some_and(|&at| at > position && self.last_around(name, position, at) > position)
    }

    /// Where `name`, assigned last at `at`, is assigned last as a function
    /// made at `position` sees it.
    fn last_around(&self, name: &str, position: u32, at: u32) -> u32 {
        let loops = self.loops.get_or_init(|| {
            let mut loops = Vec::new();
            outermost_loops(self.body.iter().flatten(), &mut loops);
            loops.into()
        });
        // (They are in the order of the source.)
        let around = loops.get(loops.partition_point(|l| l.span.end <= position));
        let around = around.filter(|l| l.span.start <= position && at <= l.span.end);
        around.map_or(at, |l| l.last.get(name).copied().unwrap_or(0))
    }

    /// What `w` has found in a function with the statements `body`.
    fn of(w: Walker, body: Option<ast::Stmts>) -> Self {
        let last = w.last.into_iter();
        Self {
            by_closures: owned(w.nested_assigned),
            last: last.map(|(name, at)| (name.to_string(), at)).collect(),
            body,
            loops: OnceCell::new(),
        }
    }
}

/// A loop a function may be made in. A variable declared in it is a new one
/// each time around, so the function may see what it was narrowed to though the
/// loop assigns it.
struct Loop {
    span: Span,
    /// As [`Assigned::last`], for the assignments in the loop: at the end of
    /// the outermost loop the variable lives through.
    last: HashMap<String, u32>,
}

/// Adds the outermost loops in `stmts` to `loops`.
fn outermost_loops<'a>(stmts: impl IntoIterator<Item = &'a ast::Stmt>, loops: &mut Vec<Loop>) {
    use ast::StmtKind as S;
    for s in stmts {
        match &s.kind {
            S::While { .. }
            | S::DoWhile { .. }
            | S::For { .. }
            | S::ForOf { .. }
            | S::ForIn { .. } => {
                let mut lives = Lives::default();
                lives.visit_stmt(&mut s.clone());
                loops.push(Loop {
                    span: s.span,
                    last: lives.last,
                });
            }
            S::If { then, else_, .. } => {
                outermost_loops([&**then].into_iter().chain(else_.as_deref()), loops);
            }
            S::Labeled { body, .. } => outermost_loops([&**body], loops),
            S::Block(b) => outermost_loops(&b.stmts, loops),
            S::Switch { cases, .. } => {
                outermost_loops(
                    cases.iter().flat_map(|c| c.body.iter()).collect::<Vec<_>>(),
                    loops,
                );
            }
            S::Try {
                body,
                catch,
                finally,
            } => {
                let catch = catch.as_ref().map(|c| &c.body);
                for b in [Some(body), catch, finally.as_ref()].into_iter().flatten() {
                    outermost_loops(&b.stmts, loops);
                }
            }
            _ => {}
        }
    }
}

/// The type variable `name` of `outer`, captured from `source`, is narrowed to
/// there when nothing assigns it any more after a closure made at `position`
/// (as in TypeScript).
fn still_narrowed(outer: &FnCtx, source: CaptureSource, name: &str, position: u32) -> Option<Ty> {
    let key = match source {
        CaptureSource::Local(id) => NKey::Local(id),
        CaptureSource::Capture(i) => NKey::Capture(i),
    };
    let known = outer.known(&key);
    known.filter(|_| !outer.assigned.after(name, position))
}

/// The assignments in the function of `params` and `body`.
pub(crate) fn closure_assigned(params: &[ast::Param], body: &ast::Stmts) -> Assigned {
    let mut w = Walker::of_function(params);
    w.stmts(body);
    Assigned::of(w, Some(body.clone()))
}

/// The variables that the function of `params` and `body` assigns.
pub(crate) fn assigned_names(params: &[ast::Param], body: &[ast::Stmt]) -> HashSet<String> {
    let mut names = crate::types::narrow::assigned_paths(body).0;
    names.extend(owned(Walker::of_function(params).assigned));
    names
}

/// [`closure_assigned`] of a module: its top-level statements `top` and its
/// functions.
pub(crate) fn closure_assigned_by<'a>(
    top: &ast::Stmts,
    functions: impl Iterator<Item = &'a ast::FnDecl>,
) -> Assigned {
    let mut w = Walker::default();
    for f in functions {
        w.function(&f.params, |w| w.stmts(&f.body.stmts));
    }
    w.stmts(top);
    Assigned::of(w, Some(top.clone()))
}

/// [`closure_assigned`] of an expression body.
pub(crate) fn closure_assigned_expr(params: &[ast::Param], e: &ast::Expr) -> Assigned {
    let mut w = Walker::of_function(params);
    w.expr(e);
    Assigned::of(w, None)
}

pub(crate) fn boxed_names_expr(params: &[ast::Param], e: &ast::Expr) -> HashSet<String> {
    let mut w = Walker::of_function(params);
    w.expr(e);
    w.boxed()
}

/// The names a function body refers to (also in nested functions).
pub(crate) fn names_used(body: &[ast::Stmt]) -> HashSet<String> {
    let mut w = Walker {
        depth: 1,
        ..Walker::default()
    };
    w.stmts(body);
    w.nested.names().map(str::to_string).collect()
}

/// Whether a function inside `e` refers to `name` (a variable used in its
/// own initializer, e.g. `const t = setInterval(() => clearInterval(t))`).
/// One of a module or namespace is referred to by its [`own_name`].
pub(crate) fn refers_in_closure(name: &str, e: &ast::Expr) -> bool {
    let mut w = Walker::default();
    w.expr(e);
    w.nested.contains(own_name(name))
}

/// What one of several calls, whose results are `rets`, gives: nothing when
/// none does, else `undefined` for those (`void | number`).
pub(crate) fn result_of_one(rets: impl Iterator<Item = Ty>) -> Ty {
    let given = |t| if t == Ty::Void { Ty::Undefined } else { t };
    let rets: Vec<Ty> = rets.collect();
    match rets.iter().all(|t| *t == Ty::Void) {
        true => Ty::Void,
        false => Ty::union(rets.into_iter().map(given)),
    }
}

/// `x` of `N.x`: what a variable of module or namespace `N` is called in it.
pub(crate) fn own_name(name: &str) -> &str {
    crate::diagnostics::names::own_part(name)
}

/// The variable `name` declares, by its [`own_name`].
pub(crate) fn own_ident(name: &ast::Ident) -> ast::Ident {
    ast::Ident {
        name: own_name(&name.name).to_string(),
        span: name.span,
    }
}

/// The order in which to check a statement list so that function
/// declarations are hoisted as in JavaScript (`None`: as written). A
/// function declaration moves to the front of its block unless it refers
/// to a variable or class declared in the block (its captures must exist
/// when the closure is created): it then moves to just before the first
/// statement referring to it when what it refers to of the block is
/// declared before that, and otherwise stays in place. Hoisted functions
/// are ordered so that one referring to another comes after it.
///
/// A class using variables moves to before the first statement a function in
/// which uses it: declaring it does nothing by itself (see
/// [`classes_before_uses`]).
pub(crate) fn hoist_order(stmts: &[ast::Stmt]) -> Option<Vec<usize>> {
    let functions = functions_first(stmts);
    let is_class = |s: &ast::Stmt| matches!(s.kind, ast::StmtKind::LocalClass { .. });
    if !stmts.iter().any(is_class) {
        return functions;
    }
    let mut order = functions.unwrap_or_else(|| (0..stmts.len()).collect());
    classes_before_uses(stmts, &mut order);
    (!order.is_sorted()).then_some(order)
}

fn classes_before_uses(stmts: &[ast::Stmt], order: &mut [usize]) {
    fn refs(s: &ast::Stmt) -> Refs<'_> {
        let mut w = Walker::default();
        w.stmt(s);
        w.nested
    }
    let used: Vec<Refs> = stmts.iter().map(refs).collect();
    let mut at = 0;
    while at < order.len() {
        let i = order[at];
        at += 1;
        let ast::StmtKind::LocalClass {
            name,
            qualified,
            extends,
            ..
        } = &stmts[i].kind
        else {
            continue;
        };
        let declares_base = |&i: &usize| {
            let name = match &stmts[i].kind {
                ast::StmtKind::LocalClass { qualified, .. } => qualified,
                ast::StmtKind::Let { name, .. } => &name.name,
                _ => return false,
            };
            extends.as_ref() == Some(name)
        };
        let from = order[..at - 1].iter().rposition(declares_base);
        let from = from.map_or(0, |p| p + 1);
        // (The class of its static members moves with a class.)
        fn class(name: &str) -> &str {
            name.strip_suffix(ast::STATICS_CLASS).unwrap_or(name)
        }
        let names = [class(&name.name), class(qualified)];
        let uses = |&i: &usize| names.iter().any(|n| used[i].contains(n));
        if let Some(first) = order[from..at - 1].iter().position(uses) {
            order[from + first..at].rotate_right(1);
        }
    }
}

fn functions_first(stmts: &[ast::Stmt]) -> Option<Vec<usize>> {
    let funcs: Vec<usize> = (0..stmts.len())
        .filter(|&i| matches!(stmts[i].kind, ast::StmtKind::Function(_)))
        .collect();
    // Nothing to do when the functions are already first.
    if funcs.len() < 2 && funcs.iter().all(|&i| i == 0) {
        return None;
    }
    // Where each variable, class and function of the block is declared.
    let mut decl_of: HashMap<&str, usize> = HashMap::default();
    for (i, s) in stmts.iter().enumerate() {
        match &s.kind {
            ast::StmtKind::Let { name, .. }
            | ast::StmtKind::LocalClass { name, .. }
            | ast::StmtKind::LocalGenericFn { name, .. } => {
                decl_of.entry(&name.name).or_insert(i);
            }
            ast::StmtKind::LetPattern { pattern, .. } => {
                pattern.each_name(&mut |n| {
                    decl_of.entry(&n.name).or_insert(i);
                });
            }
            _ => {}
        }
    }
    let declared: HashSet<&str> = decl_of.keys().copied().collect();
    let mut all: Vec<(usize, &str, Refs)> = Vec::new();
    for &i in &funcs {
        let ast::StmtKind::Function(f) = &stmts[i].kind else {
            unreachable!("a function declaration")
        };
        let mut w = Walker::default();
        w.function(&f.params, |w| w.stmts(&f.body.stmts));
        // (Variables its types name, `x: typeof image`, as well.)
        for t in f.params.iter().filter_map(|p| p.ty.as_ref()).chain(&f.ret) {
            crate::types::typeops::typeof_names(t, &mut |name| w.nested.insert(name));
        }
        decl_of.entry(&f.name.name).or_insert(i);
        all.push((i, &f.name.name, w.nested));
    }
    let mut left: Vec<(usize, &str, Refs)> = all
        .iter()
        .filter(|(_, _, refs)| !refs.names().any(|n| declared.contains(n)))
        .cloned()
        .collect();
    // A function referring to one that stays in place stays as well (it
    // would be checked before the other is declared).
    loop {
        let staying: HashSet<&str> = all
            .iter()
            .filter(|(i, ..)| !left.iter().any(|(k, ..)| k == i))
            .map(|&(_, name, _)| name)
            .collect();
        let before = left.len();
        left.retain(|(_, _, refs)| !refs.names().any(|n| staying.contains(n)));
        if left.len() == before {
            break;
        }
    }
    let staying: Vec<(usize, &str, Refs)> = all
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
    // (What the functions read captured variables from.)
    let this = |s: &ast::Stmt| matches!(&s.kind, ast::StmtKind::Let { name, .. } if name.name == ast::CLASS_THIS);
    if stmts.first().is_some_and(this) {
        order.retain(|&i| i != 0);
        order.insert(0, 0);
    }
    // The others: before the first statement referring to them, when what
    // they refer to of the block is declared before it (`effect(() =>
    // refresh()); function refresh() { … }`).
    if !staying.is_empty() {
        let uses: Vec<Refs> = stmts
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
                let ready = refs.names().all(|r| match decl_of.get(r) {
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
pub(crate) struct ForwardRefs<'a> {
    /// `(index of the first statement referring to it, index of the
    /// declaration)`.
    pub first: Vec<(usize, usize)>,
    /// For each statement, the names nested functions in it refer to.
    pub refs: Vec<Refs<'a>>,
    /// The index of each variable or function declaration, by name.
    pub decls: HashMap<&'a str, usize>,
}

impl ForwardRefs<'_> {
    /// The declarations to declare before statement `i`: those first
    /// referred to there, and (for their types) the declarations from it on
    /// they refer to, in the order written: `stmts[i]` itself only when it
    /// is a function of a written type.
    pub fn before(&self, stmts: &[ast::Stmt], i: usize) -> Vec<usize> {
        let typed = matches!(
            &stmts[i].kind,
            ast::StmtKind::Function(f) if f.ret.is_some() && f.params.iter().all(|p| p.ty.is_some())
        );
        let mut set: Vec<usize> = self
            .first
            .iter()
            .filter(|(at, _)| *at == i)
            .map(|&(_, j)| j)
            .collect();
        let mut k = 0;
        while k < set.len() {
            for name in self.refs[set[k]].names() {
                if let Some(&d) = self.decls.get(name) {
                    if (d > i || (d == i && typed)) && !set.contains(&d) {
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
pub(crate) fn forward_refs(stmts: &[ast::Stmt]) -> ForwardRefs<'_> {
    let mut refs: Vec<Refs> = Vec::with_capacity(stmts.len());
    let mut first = Vec::new();
    let mut decls = HashMap::default();
    for (j, s) in stmts.iter().enumerate() {
        let mut names: Vec<&ast::Ident> = Vec::new();
        match &s.kind {
            ast::StmtKind::Let {
                kind: ast::LetKind::Const | ast::LetKind::Let,
                name,
                init: Some(_),
                ..
            } => names.push(name),
            // (Assigned after that.)
            ast::StmtKind::Let {
                name,
                ty: Some(_),
                init: None,
                ..
            } => names.push(name),
            ast::StmtKind::LetPattern { pattern, .. } => {
                pattern.each_name(&mut |name| names.push(name));
            }
            ast::StmtKind::Function(f) => names.push(&f.name),
            _ => {}
        }
        let mut at = None;
        for name in names {
            decls.entry(name.name.as_str()).or_insert(j);
            let used = refs.iter().position(|r| r.contains(name.name.as_str()));
            at = at.into_iter().chain(used).min();
        }
        first.extend(at.map(|i| (i, j)));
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

/// Names referred to, and when.
#[derive(Default, Clone)]
pub(crate) struct Refs<'a> {
    /// The last reference to each name.
    last: HashMap<&'a str, u32>,
    /// For each reference, the one before it to the same name (itself for
    /// the first).
    before: Vec<u32>,
}

impl<'a> Refs<'a> {
    fn insert(&mut self, name: &'a str) {
        let at = self.len();
        self.before.push(self.last.insert(name, at).unwrap_or(at));
    }

    fn len(&self) -> u32 {
        self.before.len() as u32
    }

    fn contains(&self, name: &str) -> bool {
        self.last.contains_key(name)
    }

    fn names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.last.keys().copied()
    }

    /// Whether one of the references `range` is to `name`.
    fn in_range(&self, range: &Range<u32>, name: &str) -> bool {
        let Some(&(mut at)) = self.last.get(name) else {
            return false;
        };
        while at >= range.end {
            let before = self.before[at as usize];
            if before == at {
                return false;
            }
            at = before;
        }
        range.contains(&at)
    }
}

/// Finds [`Loop::last`]. What nested functions assign is left out: it counts
/// wherever it is (see [`Assigned::by_closure`]).
#[derive(Default)]
struct Lives {
    last: HashMap<String, u32>,
    /// The ends of the loops being walked, the outermost first.
    loops: Vec<u32>,
    /// How many of `loops` are around each variable declared in them.
    around: HashMap<String, usize>,
    /// Those declared, innermost last, with what `around` had before.
    declared: Vec<(String, Option<usize>)>,
}

impl Lives {
    fn declare(&mut self, name: &str, around: usize) {
        let before = self.around.insert(name.to_string(), around);
        self.declared.push((name.to_string(), before));
    }

    /// Declares the variables of `s`, where `inside` loops are around them.
    fn declare_in(&mut self, s: &ast::Stmt, inside: usize) {
        use ast::StmtKind as S;
        let around = |kind: ast::LetKind| match kind {
            ast::LetKind::Var => 0,
            _ => inside,
        };
        match &s.kind {
            S::Let { name, kind, .. } => self.declare(&name.name, around(*kind)),
            S::LetPattern { pattern, kind, .. } => {
                pattern.each_name(&mut |n| self.declare(&n.name, around(*kind)));
            }
            _ => {}
        }
    }

    /// Forgets the variables declared after the first `n`.
    fn forget(&mut self, n: usize) {
        for (name, before) in self.declared.drain(n..).rev() {
            match before {
                Some(around) => self.around.insert(name, around),
                None => self.around.remove(&name),
            };
        }
    }

    fn assigned_at(&mut self, name: &ast::Ident, position: u32) {
        let around = self.around.get(&name.name).copied().unwrap_or(0);
        let end = self.loops.get(around).copied().unwrap_or(0);
        let last = self.last.entry(name.name.clone()).or_default();
        *last = (*last).max(position).max(end);
    }
}

impl VisitMut for Lives {
    fn visit_fn(&mut self, _: &mut ast::FnDecl) {}

    fn visit_lambda(&mut self, _: &mut ast::Lambda) {}

    fn visit_block(&mut self, b: &mut ast::Block) {
        let declared = self.declared.len();
        visit::walk_block(self, b);
        self.forget(declared);
    }

    fn visit_stmt(&mut self, s: &mut ast::Stmt) {
        use ast::StmtKind as S;
        let (declared, inside) = (self.declared.len(), self.loops.len());
        let is_loop = matches!(
            s.kind,
            S::While { .. } | S::DoWhile { .. } | S::For { .. } | S::ForOf { .. } | S::ForIn { .. }
        );
        if is_loop {
            self.loops.push(s.span.end);
        }
        match &s.kind {
            S::Let { .. } | S::LetPattern { .. } => self.declare_in(s, inside),
            S::ForOf { name, .. } | S::ForIn { name, .. } => {
                self.declare(&name.name, self.loops.len());
            }
            _ => {}
        }
        match &mut s.kind {
            S::Switch { disc, cases } => {
                self.visit_expr(disc);
                // (Those of each case are of all.)
                for s in cases.iter().flat_map(|c| c.body.iter()) {
                    self.declare_in(s, inside);
                }
                for c in cases {
                    if let Some(t) = &mut c.test {
                        self.visit_expr(t);
                    }
                    for s in &mut c.body {
                        self.visit_stmt(s);
                    }
                }
            }
            S::For {
                init: Some(init),
                cond,
                update,
                body,
            } => {
                // (Each has the value the last one was given.)
                self.declare_in(init, inside);
                visit::walk_stmt(self, init);
                for e in cond.iter_mut().chain(update) {
                    self.visit_expr(e);
                }
                self.visit_stmt(body);
            }
            _ => visit::walk_stmt(self, s),
        }
        if is_loop {
            self.loops.pop();
        }
        if is_loop || matches!(s.kind, S::Switch { .. }) {
            self.forget(declared);
        }
    }

    fn visit_expr(&mut self, e: &mut ast::Expr) {
        use ast::ExprKind as E;
        match &e.kind {
            E::Assign { target, .. } | E::Update { target, .. } => {
                if let E::Ident(name) = &target.kind {
                    self.assigned_at(name, target.span.end);
                }
            }
            E::AssignPattern { pattern, .. } => {
                pattern.each_name(&mut |name| self.assigned_at(name, name.span.end));
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }
}

#[derive(Default)]
struct Walker<'a> {
    depth: usize,
    /// What nested functions refer to.
    nested: Refs<'a>,
    assigned: HashSet<&'a str>,
    /// Names assigned inside nested functions.
    nested_assigned: HashSet<&'a str>,
    /// See [`Assigned::last`].
    last: HashMap<&'a str, u32>,
    /// The end of the outermost loop being walked.
    loop_end: Option<u32>,
    /// Inside nested functions: the names their scopes declare, which
    /// hide the enclosing function's variables of those names.
    scopes: Vec<HashSet<&'a str>>,
    /// For each statement list being walked: which of `nested` are in its
    /// statements walked so far.
    earlier: Vec<Range<u32>>,
}

impl<'a> Walker<'a> {
    /// The variables to box: assigned, and referenced by a nested function.
    fn boxed(&self) -> HashSet<String> {
        let names = self.assigned.iter().filter(|n| self.nested.contains(n));
        names.map(ToString::to_string).collect()
    }

    /// What has seen the default values of a function's `params`.
    fn of_function(params: &'a [ast::Param]) -> Self {
        let mut w = Self::default();
        w.defaults(params);
        w
    }

    /// The default values of a function's `params`, also in their patterns.
    fn defaults(&mut self, params: &'a [ast::Param]) {
        for p in params {
            if let Some(d) = &p.default {
                self.expr(d);
            }
            if let Some(pattern) = &p.pattern {
                self.pattern(pattern, false);
            }
        }
    }

    /// Whether `name` is a variable of the nested function being walked.
    fn shadowed(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    /// Declares `name` in the innermost scope of a nested function.
    fn declare(&mut self, name: &'a str) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name);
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
    fn function(&mut self, params: &'a [ast::Param], f: impl FnOnce(&mut Self)) {
        self.depth += 1;
        let mut names: HashSet<&str> = HashSet::default();
        for p in params {
            names.insert(&p.name.name);
            if let Some(pat) = &p.pattern {
                pat.each_name(&mut |n| {
                    names.insert(&n.name);
                });
            }
        }
        self.scopes.push(names);
        self.defaults(params);
        f(self);
        self.scopes.pop();
        self.depth -= 1;
    }

    /// `new N.C()`: `N` is used, or the local class `#local1.C`.
    fn class_ref(&mut self, name: &'a str) {
        let used = match name.starts_with(LOCAL_NS) {
            true => name,
            false => name.split('.').next().unwrap_or(name),
        };
        self.nested.insert(used);
    }

    fn stmts(&mut self, stmts: &'a [ast::Stmt]) {
        // (In the order they are checked in, hoisted functions first.)
        let order: Vec<usize> = hoist_order(stmts).unwrap_or_else(|| (0..stmts.len()).collect());
        let start = self.nested.len();
        self.earlier.push(start..start);
        for i in order {
            self.stmt(&stmts[i]);
            if let Some(e) = self.earlier.last_mut() {
                e.end = self.nested.len();
            }
        }
        self.earlier.pop();
    }

    /// A variable or function declared after a nested function in an
    /// earlier statement of its list referring to it: assigned after that
    /// function captured it (see `Checker::forward_decls`).
    fn declared_late(&mut self, name: &'a str) {
        let earlier = self.earlier.last();
        if earlier.is_some_and(|e| self.nested.in_range(e, name)) {
            self.assigned.insert(name);
        }
    }

    /// Notes that `name` is assigned at `position`.
    fn assigned_at(&mut self, name: &'a str, position: u32) {
        self.assigned.insert(name);
        let last = self.last.entry(name).or_default();
        *last = (*last).max(position).max(self.loop_end.unwrap_or(0));
    }

    fn stmt(&mut self, s: &'a ast::Stmt) {
        use ast::StmtKind as S;
        let is_loop = matches!(
            s.kind,
            S::While { .. } | S::DoWhile { .. } | S::For { .. } | S::ForOf { .. } | S::ForIn { .. }
        );
        let outer = self.loop_end;
        if is_loop {
            self.loop_end.get_or_insert(s.span.end);
        }
        self.stmt_in_loop(s);
        self.loop_end = outer;
    }

    fn stmt_in_loop(&mut self, s: &'a ast::Stmt) {
        use ast::StmtKind as S;
        match &s.kind {
            S::Let { init, name, .. } => {
                self.declared_late(&name.name);
                self.declare(&name.name);
                if let Some(e) = init {
                    // `const t = setInterval(() => clearInterval(t))`: the
                    // variable is assigned after the closure captures it.
                    if refers_in_closure(&name.name, e) {
                        self.assigned.insert(&name.name);
                    }
                    self.expr(e);
                }
            }
            S::Using { init, name, .. } => {
                if refers_in_closure(&name.name, init) {
                    self.assigned.insert(&name.name);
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
                pattern.each_name(&mut |n| {
                    self.declared_late(&n.name);
                    self.declare(&n.name);
                });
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
                uses.iter().for_each(|name| self.nested.insert(name));
                for name in assigns {
                    self.assigned_at(name, u32::MAX);
                }
            }
            S::LocalGenericFn { .. } | S::LocalType { .. } => {}
            S::Break(_) | S::Continue(_) | S::Empty => {}
        }
    }

    /// The defaults of a pattern, and (in assignments) its targets.
    fn pattern(&mut self, p: &'a ast::Pattern, assigns: bool) {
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
                    if let Some(key) = &el.key {
                        self.expr(key);
                    }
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

    fn target(&mut self, t: &'a ast::Expr) {
        if let ast::ExprKind::Ident(id) = &t.kind {
            if self.shadowed(&id.name) {
                return;
            }
            self.assigned_at(&id.name, t.span.end);
            if self.depth > 0 {
                self.nested_assigned.insert(&id.name);
            }
            if self.depth > 0 {
                self.nested.insert(&id.name);
            }
        } else {
            self.expr(t);
        }
    }

    fn expr(&mut self, e: &'a ast::Expr) {
        use ast::ExprKind as E;
        match &e.kind {
            E::Ident(id) => {
                if self.depth > 0 && !self.shadowed(&id.name) {
                    self.nested.insert(&id.name);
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
                        ast::ObjEntry::Computed(k, v, _) => {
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
                    self.class_ref(&class.name);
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
                    self.class_ref(&class.name);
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
            // (Compiled when parsed, see `crate::syntax::jsx`.)
            E::JsxElement(_) => {}
            E::Jsx(x, _) => {
                self.expr(x);
                // (`ref={v}` may be assigned the node by a function, see
                // `jsx_ref_assign`.)
                if let Some(t) = jsx_ref_target(x) {
                    self.function(&[], |w| w.target(t));
                }
            }
            E::Comma(items) | E::Later(items) => items.iter().for_each(|x| self.expr(x)),
            E::Await(x) | E::IfDefined(x) => self.expr(x),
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
                uses.iter().for_each(|name| self.nested.insert(name));
                for name in assigns {
                    self.assigned_at(name, u32::MAX);
                }
            }
            E::Number { .. }
            | E::Bool(_)
            | E::Str(_)
            | E::This
            | E::Super
            | E::Null
            | E::ImportMeta(_) => {}
        }
    }
}

/// What a lambda is expected as: a function of these parameters, the last a
/// rest parameter with `rest`, that gives a `ret` (`None`: not known yet).
#[derive(Clone, PartialEq)]
pub(crate) struct Context {
    pub params: Vec<Ty>,
    pub rest: bool,
    pub ret: Option<Ty>,
}

impl Context {
    /// The function type, once all of it is known.
    pub fn function(self) -> Option<Ty> {
        Some(Ty::func_rest(self.params, self.ret?, self.rest))
    }
}

impl Checker<'_> {
    /// Resolves a name, capturing it from enclosing functions when the
    /// current function is a closure.
    pub(crate) fn resolve_name(&mut self, ctx: &mut FnCtx, name: &str) -> Option<Binding> {
        if let Some(c) = ctx.class_ref(name) {
            return Some(Binding::Class(c));
        }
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
            ctx.inherited.extend(facts);
        }
        if let Some(t) = still_narrowed(&self.outer[level], source, name, ctx.starts_at) {
            ctx.inherited.insert(NKey::Capture(index), t);
        }
        Some(index)
    }

    /// Captured variable `i`: the function (of `outer`) it is a local of,
    /// and that local.
    pub(crate) fn captured_local(&self, ctx: &FnCtx, i: u32) -> Option<(usize, LocalId)> {
        let mut source = ctx.captures[i as usize].source;
        for (level, outer) in self.outer.iter().enumerate().rev() {
            match source {
                CaptureSource::Local(id) => return Some((level, id)),
                CaptureSource::Capture(i) => source = outer.captures[i as usize].source,
            }
        }
        None
    }

    /// The overloads of captured variable `i`, a function.
    pub(crate) fn captured_overloads(
        &self,
        ctx: &FnCtx,
        i: u32,
    ) -> Option<Vec<crate::types::overload::Overload>> {
        let (level, id) = self.captured_local(ctx, i)?;
        self.outer[level].local_overloads.get(&id).cloned()
    }

    /// The type predicate of captured variable `i`, a function.
    pub(crate) fn captured_predicate(
        &self,
        ctx: &FnCtx,
        i: u32,
    ) -> Option<crate::types::ResolvedPredicate> {
        let (level, id) = self.captured_local(ctx, i)?;
        self.outer[level].local_predicates.get(&id).cloned()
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
                        c.narrow.get(&NKey::Local(*id)).copied().unwrap_or(l.ty)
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
                c.known(&NKey::Capture(i as u32)).unwrap_or(x.ty)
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
        let narrowed = still_narrowed(
            &self.outer[level - 1],
            src,
            name,
            self.outer[level].starts_at,
        );
        let c = &mut self.outer[level];
        c.inherited.extend(facts);
        c.inherited
            .extend(narrowed.map(|t| (NKey::Capture(index), t)));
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
        match self.narrowed(ctx, &NKey::Capture(index)) {
            // (A boxed variable other closures may assign is checked when
            // read, as a module variable is.)
            Some(_) if boxed && missing_ok.is_some_and(|to| self.can_coerce_to(e.ty, to)) => e,
            Some(t) if boxed => self.narrow_checked(e, t),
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
        // (`function () { return this.x; }`: its `this` is that of the type
        // expected.)
        if let (None, ast::LambdaBody::Block(b)) = (expected, &lam.body) {
            if let Some(ast::StmtKind::Let {
                name, ty: Some(_), ..
            }) = b.stmts.first().map(|s| &s.kind)
            {
                if name.name == "#this" {
                    self.error(
                        codes::NO_THIS,
                        "`this` can only be used inside methods, constructors and arrow functions \
                         within them",
                        name.span,
                    );
                    return error_expr(lam.span);
                }
            }
        }
        // `F | null` (an optional parameter) types the lambda as `F`; so does
        // any union with exactly one function member (as in tsc, the
        // contextual signature comes from the function members), or with
        // one taking as many parameters as the lambda requires (tsc drops
        // the others: `(() => E) | ((v: () => T) => E)` for `(v) => ...`). Of
        // several that take the same, its parameters are typed, not its
        // result.
        let required = lam
            .params
            .iter()
            .filter(|p| !p.optional && p.default.is_none() && !p.rest)
            .count();
        // (An interface with a call signature types it as that.)
        let expected = expected.map(|t| match t.members()[..] {
            [t] => self.function_type(t).unwrap_or(t),
            _ => Ty::union((t.members().into_iter()).map(|m| self.function_type(m).unwrap_or(m))),
        });
        let sig = expected.and_then(|t| {
            let known = |(params, ret)| (params, Some(ret));
            t.non_null().signature().map(known).or_else(|| {
                let members: Vec<Ty> = t
                    .members()
                    .into_iter()
                    .filter(|m| m.signature().is_some())
                    .collect();
                let one = |ms: Vec<Ty>| match ms.as_slice() {
                    [m] => m.signature().map(known),
                    [m, others @ ..] => {
                        let (params, _) = m.signature()?;
                        let same = |o: &Ty| {
                            o.has_rest() == m.has_rest()
                                && o.signature().is_some_and(|(ps, _)| ps == params)
                        };
                        others.iter().all(same).then_some((params, None))
                    }
                    [] => None,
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
        match sig {
            Some((params, ret)) => {
                let context = Context {
                    params: params.to_vec(),
                    rest: rest_expected,
                    ret,
                };
                self.check_lambda_in(ctx, lam, Some(context))
            }
            None => self.check_lambda_in(ctx, lam, None),
        }
    }

    /// Checks a lambda expected as a function of the type `context` says.
    pub(crate) fn check_lambda_in(
        &mut self,
        ctx: &mut FnCtx,
        lam: &ast::Lambda,
        context: Option<Context>,
    ) -> hir::Expr {
        if let Some(lam) = self.unpacked_rest(ctx, lam, context.as_ref()) {
            return self.check_lambda_in(ctx, &lam, context);
        }
        let Some(Context { params, rest, ret }) = context else {
            return self.check_lambda_with(ctx, lam, None, None);
        };
        if rest {
            let ps = &params;
            if let Some(gathered) = gather_rest(lam, ps) {
                return self.check_lambda_with(ctx, &gathered, Some(params), ret);
            }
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
                return self.check_lambda_with(ctx, &padded, Some(tys), ret);
            }
        }
        self.check_lambda_with(ctx, lam, Some(params), ret)
    }

    /// `lam` when its rest parameter is a tuple, `(...args: [A, B]) => ...` or
    /// `(...args) => ...` for a function of a number of parameters: a
    /// function of its elements, that makes the tuple of them. (A function
    /// type has the parameters one by one, see `spread_rest_tuple`.)
    fn unpacked_rest(
        &mut self,
        ctx: &FnCtx,
        lam: &ast::Lambda,
        context: Option<&Context>,
    ) -> Option<ast::Lambda> {
        let (rest, fixed) = lam.params.split_last().filter(|(p, _)| p.rest)?;
        let at = fixed.len();
        let ty = match (&rest.ty, context) {
            (Some(te), _) => {
                let (ty, d) = self.speculate(|c| c.resolve_type_in(ctx, te));
                let of_param = matches!(te, ast::TypeExpr::Named(_));
                if d.has_errors() || (ty == Ty::array(Ty::Never) && !of_param) {
                    return None;
                }
                ty
            }
            (None, Some(c)) if !c.rest => self.arguments_type(&c.params, at),
            // (Of a function with other parameters before its rest: an array
            // of them all.)
            (None, Some(c)) if at + 1 < c.params.len() => {
                let (last, before) = c.params[at..].split_last()?;
                let all = before
                    .iter()
                    .copied()
                    .chain(last.elem())
                    .collect::<Vec<_>>();
                match all.contains(&Ty::Any) {
                    true => Ty::array(Ty::Any),
                    false => Ty::array(Ty::union(all)),
                }
            }
            _ => return None,
        };
        let more = match context {
            Some(c) if c.rest && rest.ty.is_none() => c.params.len() - 1 - at,
            _ => 0,
        };
        let elems = match crate::types::typeops::tuple_elems(ty) {
            Some(elems) => elems,
            None if more > 0 => context?.params[at..at + more].to_vec(),
            None if ty == Ty::array(Ty::Never) => Vec::new(),
            None => return None,
        };
        let span = rest.span;
        let mut out = lam.clone();
        out.params.pop();
        let mut args = Vec::new();
        for (i, t) in elems.iter().enumerate() {
            let mut p = unused_param(at + i, span, false);
            p.ty = Some(ast::TypeExpr::Internal(t.to_raw(), span));
            args.push(name_expr(&p.name.name, span));
            out.params.push(p);
        }
        if more > 0 {
            let mut p = unused_param(at + more, span, true);
            p.ty = Some(ast::TypeExpr::Internal(
                context?.params.last()?.to_raw(),
                span,
            ));
            args.push(ast::Expr {
                kind: ast::ExprKind::Spread(Box::new(name_expr(&p.name.name, span))),
                span,
            });
            out.params.push(p);
        }
        let args = ast::Expr {
            kind: ast::ExprKind::Array(args),
            span,
        };
        let missing = (rest.pattern.is_none())
            .then(|| ty.tuple_required().filter(|n| *n < elems.len()))
            .flatten();
        let ty = Some(ast::TypeExpr::Internal(ty.to_raw(), span));
        let packed = ast::Stmt {
            kind: match &rest.pattern {
                None => ast::StmtKind::Let {
                    kind: ast::LetKind::Let,
                    name: rest.name.clone(),
                    ty,
                    init: Some(args),
                },
                Some(pattern) => ast::StmtKind::LetPattern {
                    kind: ast::LetKind::Let,
                    pattern: pattern.clone(),
                    ty,
                    init: args,
                },
            },
            span,
        };
        let to_void = context.is_some_and(|c| c.ret == Some(Ty::Void));
        let mut prologue = vec![packed];
        if let Some(n) = missing {
            let n = ast::ExprKind::Number {
                value: n as f64,
                is_int: true,
            };
            let args = vec![
                name_expr(&rest.name.name, span),
                ast::Expr { kind: n, span },
            ];
            let call = crate::types::destructure::prelude_call(
                crate::types::prelude::PreludeFn::WithoutMissing.symbol(),
                args,
                span,
            );
            prologue.push(ast::Stmt {
                kind: ast::StmtKind::Expr(call),
                span,
            });
        }
        out.body = with_prologue(&lam.body, prologue, to_void && lam.ret.is_none());
        Some(out)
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
        // (A lambda's body widens its literals as usual, but one a transform
        // made for an expression of the source: see `Module::narrowing_fns`.)
        if self.infer_literals && !self.module.narrowing_fns.contains(&lam.span) {
            self.infer_literals = false;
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
        let takes_groups = self.takes_groups;
        let (params, defaults) =
            self.closure_params_in(ctx, &lam.params, expected_params.as_deref());
        let ret = match &lam.ret {
            Some(t) => Some(self.resolve_type_in(ctx, t)),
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
            Some(e) => boxed_names_expr(&lam.params, e),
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
                value_name: value_name(lam),
                params: &lam.params,
                param_tys: params,
                defaults,
                ret,
                stmts: &body_stmts,
                expr: body_expr,
                boxed,
                self_name,
                takes_groups,
                lexical_this: lam.is_arrow,
                resumable: None,
                predicate: is_predicate(lam.ret.as_ref()),
                is_expression: true,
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
        out.body = with_prologue(&lam.body, lets, expected_ret == Some(Ty::Void));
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
                inferred_name: None,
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
        let (tys, defaults) = self.closure_params_in(ctx, &f.params, None);
        params.extend(tys);
        let rest = f.params.last().is_some_and(|p| p.rest);
        let ret = f.ret.as_ref().map(|t| self.resolve_type_in(ctx, t));
        let boxed = boxed_names(&f.params, &f.body.stmts);
        let closure = self.check_closure_body(
            ctx,
            ClosureSpec {
                name: f.name.name.clone(),
                value_name: written_name(&f.name.name),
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
                takes_groups: false,
                lexical_this: false,
                resumable: None,
                predicate: is_predicate(f.ret.as_ref()),
                is_expression: false,
                span: f.span,
            },
        );
        let local = ctx.add_local(&f.name.name, closure.ty);
        if let Some(sigs) = overloads {
            ctx.local_overloads.insert(local, sigs);
        }
        if let Some(pred) = self.resolve_predicate(&f.params, f.ret.as_ref()) {
            ctx.local_predicates.insert(local, pred);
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

    /// The names of module variable `g`, and whether it can be assigned by
    /// each.
    fn names_of_global(&mut self, g: hir::GlobalId) -> &[(String, bool)] {
        let version = self.module_scope.version;
        if self.global_names.0 != version {
            let mut names: HashMap<hir::GlobalId, Vec<(String, bool)>> = HashMap::default();
            for (name, b) in self.module_scope.iter() {
                if let Binding::Global { id, mutable } = *b {
                    names.entry(id).or_default().push((name.clone(), mutable));
                }
            }
            self.global_names = (version, names);
        }
        self.global_names.1.get(&g).map_or(&[], Vec::as_slice)
    }

    fn check_closure_body(&mut self, ctx: &mut FnCtx, spec: ClosureSpec<'_>) -> hir::Expr {
        let outer = std::mem::take(&mut self.takes_groups);
        let closure = self.checked_closure(ctx, spec);
        self.takes_groups = outer;
        closure
    }

    fn checked_closure(&mut self, ctx: &mut FnCtx, spec: ClosureSpec<'_>) -> hir::Expr {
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
        let mut resumable = spec.resumable;
        let (child, params, body, ret) = loop {
            let mut child = FnCtx::new(ret_mode, false, self.globals.len());
            // (A generator without a return type: a first pass infers it.)
            let first_pass = resumable.is_some_and(|r| r.infers_generator());
            child.inferred_yields = first_pass.then(Default::default);
            child.boxed_names = spec.boxed.clone();
            child.starts_at = spec.span.start;
            child.assigned = match spec.expr {
                Some(e) => closure_assigned_expr(spec.params, e),
                None => closure_assigned(spec.params, spec.stmts),
            };
            child.assigned_names = match spec.expr {
                Some(_) => None,
                None => Some(assigned_names(spec.params, spec.stmts)),
            };
            child.is_lambda = true;
            child.inherits_fields = self.module.narrowing_fns.contains(&spec.span);
            child.void_from_context = self.contextual_void.contains(&spec.span);
            child.lexical_this = spec.lexical_this;
            child.class_scope = ctx.class_scope;
            child.static_this = ctx.static_this;
            child.this_class = if spec.lexical_this {
                ctx.this_class
            } else {
                None
            };
            child.self_name = self_name.clone();
            // Inherit narrowing facts for immutable (`const`) globals, and
            // those nothing assigns any more.
            for (k, &v) in &ctx.narrow {
                if let NKey::Global(g) = k {
                    let holds = self.names_of_global(*g).iter().any(|(name, mutable)| {
                        let start = spec.span.start;
                        !mutable || ctx.is_init && !ctx.assigned.after(own_name(name), start)
                    });
                    if holds {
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
                if spec.takes_groups && p.ty.is_none() && ty == Ty::union([Ty::Str, Ty::Undefined])
                {
                    child.narrow.insert(NKey::Assumed(local), Ty::Str);
                }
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
            if let Some(r) = resumable {
                self.begin_resumable(
                    ctx,
                    r.mode,
                    r.yield_ty,
                    r.next_ty,
                    r.declared.unwrap_or(Ty::Error),
                );
            }
            self.param_defaults(ctx, spec.params, &spec.defaults, &mut body);
            if let Some(e) = spec.expr {
                // `x => expr` returns the expression, `x => (a, expr)` too.
                let e = match &e.kind {
                    ast::ExprKind::Comma(items) => {
                        let (last, before) = items.split_last().expect("a comma expression");
                        for x in before {
                            body.push(hir::Stmt::Expr(self.check_expr(ctx, x, None)));
                        }
                        last
                    }
                    _ => e,
                };
                let v = match spec.ret {
                    Some(Ty::Void) => {
                        let unused = ast::Stmt {
                            kind: ast::StmtKind::Expr(e.clone()),
                            span: e.span,
                        };
                        self.check_stmt(ctx, &unused, &mut body);
                        None
                    }
                    Some(Ty::Bool) => Some(self.check_condition_result(ctx, e)),
                    Some(t) => Some(self.check_expr_coerce(ctx, e, t)),
                    None => {
                        // (A union of literals is the result type, as for
                        // `return`.)
                        self.keep_literal_unions = true;
                        let v = self.check_expr(ctx, e, None);
                        if v.ty == Ty::Void {
                            body.push(hir::Stmt::Expr(v));
                            None
                        } else {
                            Some(v)
                        }
                    }
                };
                // (A declared type stays that of an expression with errors.)
                if let Some(v) = v
                    .as_ref()
                    .filter(|v| v.ty != Ty::Error || spec.ret.is_none())
                {
                    ctx.ret = RetMode::Known(v.ty);
                }
                body.push(hir::Stmt::Return(v));
            } else {
                self.check_stmts(ctx, spec.stmts, &mut body);
            }
            let child = std::mem::replace(ctx, self.outer.pop().expect("parent context"));
            let throws = spec.is_expression
                && matches!(child.ret, RetMode::Infer(None))
                && crate::types::stmt::only_throws(&body);
            let settled = self.finish_ret(&child, &mut body, &spec.name, spec.span);
            match settled.map(|ret| if throws { Ty::Never } else { ret }) {
                Ok(_) if guessing && child.self_used && resumable.is_some() => {
                    // As in TypeScript (TS7023).
                    self.drop_diags(before, Some(spec.span));
                    self.error(
                        codes::NEEDS_RETURN_TYPE,
                        format!(
                            "{} `{}` needs an explicit return type: it calls itself",
                            resumable.map_or("function", |r| r.mode.noun()),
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
                Ok(ret) if first_pass => {
                    self.drop_diags(before, Some(spec.span));
                    if let Some(r) = &mut resumable {
                        let (ty, yield_ty, next_ty) =
                            self.inferred_generator(&child, r.mode, ret, spec.span);
                        (r.declared, r.yield_ty, r.next_ty) = (Some(ty), yield_ty, next_ty);
                    }
                    ret_mode = RetMode::Known(ret);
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
        let (child, ret, function) = if let Some(r) = resumable {
            // The state machine (see `generator`), built in the closure's
            // context.
            let (ret_ty, outer_ret) = match r.mode {
                crate::types::generator::Mode::Async => {
                    let elem = if ret == Ty::Void { Ty::Undefined } else { ret };
                    (elem, self.promise_of(elem, spec.span))
                }
                crate::types::generator::Mode::Gen | crate::types::generator::Mode::AsyncGen => {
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
        let func = self.push_synth_func(SynthFunc {
            name: spec.name.clone(),
            params: spec.param_tys.clone(),
            ret: Some(ret),
            hir: function,
            this_class: None,
            class_scope: ctx.class_scope,
        });
        if spec.predicate {
            self.predicate_closures.push(func);
        }
        if let Some(&parent) = self.checking.last() {
            self.lambda_parents.insert(func, parent);
        }
        let kind = resumable.map_or(hir::FnKind::Function, |r| r.mode.fn_kind());
        self.note_closure(func, spec.value_name, spec.params, kind);
        if let Some(parent) = self.checking.last() {
            if self.funcs[parent.0 as usize].name == "__methodOr" {
                self.note_method_value(func, "");
            }
        }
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
            Binding::Func(f) => {
                self.settle_sig(f);
                (0u8, f.0)
            }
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
        // (A function with a rest parameter keeps it, its last parameter is
        // the array of the rest arguments.)
        let (params, ret, rest, callee) = match target {
            Binding::Func(f) => {
                let ret = self.method_ret(f, span);
                let (params, given) = self.value_params(f);
                let callee = self.given_callee(f, given);
                (params, ret, self.func_shape(f).rest, Binding::Func(callee))
            }
            Binding::Host(h) => {
                let sig = &self.hosts[h.0 as usize];
                (sig.params.clone(), sig.ret, false, target)
            }
            _ => unreachable!(),
        };
        let (fty, tuple) = Self::value_type(params, ret, rest);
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
        let params = Params::closure(fty, span);
        let args = self.with_tuple(params.args(), tuple, span);
        let call = match callee {
            Binding::Func(func) => mk(ExprKind::Call { func, args }, ret, span),
            Binding::Host(host) => self.call_host(host, args, ret, span),
            _ => unreachable!(),
        };
        let body = return_call(call, ret);
        let name = format!(
            "<value of {}>",
            match target {
                Binding::Func(f) => self.funcs[f.0 as usize].name.clone(),
                Binding::Host(h) => self.hosts[h.0 as usize].name.clone(),
                _ => unreachable!(),
            }
        );
        let w = self.build_func(name, params, ret, body, &[]);
        match target {
            Binding::Func(f) => {
                let name = short_class_name(&self.funcs[f.0 as usize].name);
                let name = name
                    .strip_suffix(crate::syntax::ast::THIS_VALUE)
                    .unwrap_or(name);
                // (Of one with a variable in its place too.)
                let name = name
                    .strip_prefix(crate::diagnostics::names::BUILTIN)
                    .unwrap_or(name);
                let name = name.to_string();
                self.note_function_value(w, f, &name);
            }
            Binding::Host(h) => {
                let name = self.hosts[h.0 as usize].name.clone();
                self.note_closure(w, &name, &[], hir::FnKind::Function);
            }
            _ => unreachable!(),
        }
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
        use crate::types::generator::Mode;
        let span = lam.span;
        let mode = match (lam.is_generator, lam.is_async) {
            (true, true) => Mode::AsyncGen,
            (true, false) => Mode::Gen,
            (false, true) => Mode::Async,
            (false, false) => unreachable!("resumable lambda"),
        };
        let (param_tys, defaults) =
            self.closure_params_in(ctx, &lam.params, expected_params.as_deref());
        // (Of a generator without a return type, see `inferred_generator`.)
        let inferred = (Ty::Error, Ty::Error, Ty::Undefined);
        let (declared, body_ret, yield_ty, next_ty) = match mode {
            Mode::Async => {
                let declared = match &lam.ret {
                    Some(t) => Some(self.resolve_type_in(ctx, t)),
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
                    Some(t) => Some(self.resolve_type_in(ctx, t)),
                    None => expected_ret.filter(|t| self.generator_args(*t).is_some()),
                };
                if declared == Some(Ty::Error) {
                    return error_expr(span);
                }
                let args = declared.map(|t| self.generator_args(t));
                let Some((y, r, n)) = args.unwrap_or(Some(inferred)) else {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "the return type of a generator function must be `Generator<T>`, not \
                             `{}`",
                            declared.unwrap_or(Ty::Error)
                        ),
                        span,
                    );
                    return error_expr(span);
                };
                (declared, declared.map(|_| r), y, n)
            }
            Mode::AsyncGen => {
                let declared = match &lam.ret {
                    Some(t) => Some(self.resolve_type_in(ctx, t)),
                    None => expected_ret.filter(|t| self.async_generator_args(*t).is_some()),
                };
                if declared == Some(Ty::Error) {
                    return error_expr(span);
                }
                let args = declared.map(|t| self.async_generator_args(t));
                let Some((y, r, n)) = args.unwrap_or(Some(inferred)) else {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "the return type of an `async` generator function must be \
                             `AsyncGenerator<T>`, not `{}`",
                            declared.unwrap_or(Ty::Error)
                        ),
                        span,
                    );
                    return error_expr(span);
                };
                (declared, declared.map(|_| r), y, n)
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
                value_name: value_name(lam),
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
                takes_groups: self.takes_groups,
                lexical_this: lam.is_arrow,
                predicate: false,
                resumable: Some(ClosureResumable {
                    mode,
                    yield_ty,
                    next_ty,
                    declared,
                }),
                is_expression: false,
                span,
            },
        )
    }

    /// [`Self::closure_param_types`] of a closure in the function `ctx`,
    /// whose variables their types (`typeof x`) and default values may name.
    fn closure_params_in(
        &mut self,
        ctx: &FnCtx,
        params: &[ast::Param],
        expected: Option<&[Ty]>,
    ) -> (Vec<Ty>, Vec<Option<Ty>>) {
        let names = |(i, p): (usize, &ast::Param)| match (&p.ty, &p.default) {
            (Some(ty), _) => crate::types::typeops::has_typeof(ty),
            (None, Some(_)) => {
                let typed = expected.is_some_and(|ps| i < ps.len());
                let from = crate::types::defaults::inferred_from(p);
                !typed && !from.iter().all(|d| crate::types::defaults::is_plain(d))
            }
            (None, None) => false,
        };
        if !params.iter().enumerate().any(names) {
            return self.closure_param_types(params, expected);
        }
        let locals = self.typeof_locals_of(ctx);
        let saved = std::mem::replace(&mut self.typeof_locals, locals);
        let scope = self.default_scope_of(ctx);
        let scope = std::mem::replace(&mut self.default_scope, scope);
        let types = self.closure_param_types(params, expected);
        self.default_scope = scope;
        self.typeof_locals = saved;
        types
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
                        && crate::types::typeops::tuple_elems(ty).is_none()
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
                    None if p.default.is_some() => {
                        let inside: Vec<Ty> = (defaults.iter().zip(&tys))
                            .map(|(d, &t): (&Option<Ty>, _)| d.unwrap_or(t))
                            .collect();
                        let this = self.default_scope.this;
                        self.declared_param_type(p, &params[..i], &inside, this)
                    }
                    None => {
                        self.implicit_any(p);
                        Ty::Error
                    }
                },
            };
            if p.default.is_some() && ty != Ty::Error && (exp != Some(ty) || may_be_undefined(ty)) {
                defaults.push(Some(ty));
                tys.push(Ty::union([ty, Ty::Undefined]));
            } else {
                // (A default value never used, when the function is one that
                // always gets the argument.)
                defaults.push(None);
                tys.push(ty);
            }
        }
        // (One without types is of the context's function type.)
        if params.iter().all(|p| p.ty.is_some() || p.default.is_some()) {
            let rest = params.last().is_some_and(|p| p.rest);
            self.note_required(&tys, ast::required_params(params), rest);
        }
        (tys, defaults)
    }

    /// Declares the parameters with default values at the start of a
    /// function body: `let p: T = #default === undefined ? value : #default`,
    /// and the variables of the destructured ones, in order.
    pub(crate) fn param_defaults(
        &mut self,
        ctx: &mut FnCtx,
        params: &[ast::Param],
        defaults: &[Option<Ty>],
        out: &mut Vec<hir::Stmt>,
    ) {
        for (i, (p, d)) in params.iter().zip(defaults).enumerate() {
            let pattern = std::slice::from_ref(p);
            let (Some(ty), Some(value)) = (d, &p.default) else {
                self.param_patterns(ctx, pattern, out);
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
            self.param_patterns(ctx, pattern, out);
        }
    }

    /// The function type of a function with properties (its `#call` member, see
    /// [`ast::CALL_MEMBER`]).
    pub(crate) fn function_type(&mut self, t: Ty) -> Option<Ty> {
        if self.generic_function(t).is_some() {
            let undefined = ExprKind::Const(hir::Const::Undefined);
            let value = mk(undefined, t, Span::default());
            return Some(self.function_of(value, None)?.ty);
        }
        if self.is_generic_function_type(t) {
            return self.generic_context(t);
        }
        let members = self.members_of(t)?;
        let call = members.fields.iter().find(|f| f.0 == ast::CALL_MEMBER)?;
        Some(call.1)
    }

    /// The generic function that values of type `t` are, if they are one (see
    /// `syntax`'s `Lowerer::local_generic_fn`): the class and its method.
    pub(crate) fn generic_function(
        &self,
        t: Ty,
    ) -> Option<(usize, &crate::types::class::GenericMethod)> {
        let class = self.class_index(t)?;
        let mut methods = self.classes[class].generic_methods.iter();
        Some((class, methods.find(|g| g.name == ast::CALL_METHOD)?))
    }

    /// The function of `obj`, a function with properties or a generic one:
    /// of that, its instance for the function type `target`.
    pub(crate) fn function_of(&mut self, obj: hir::Expr, target: Option<Ty>) -> Option<hir::Expr> {
        let span = obj.span;
        let target = target.filter(|t| t.non_null().signature().is_some());
        if self.is_generic_function_type(obj.ty) {
            return Some(self.generic_iface_value(obj, ast::CALL_METHOD, Err(target), span));
        }
        let named = (self.class_index(obj.ty)).and_then(|c| self.named_functions.get(&c).copied());
        if let Some(template) = named {
            return Some(self.generic_value(template, &[], target, span));
        }
        let generic = self.generic_function(obj.ty);
        let Some((class, g)) = generic.map(|(c, g)| (c, g.clone())) else {
            return self.call_member(obj);
        };
        Some(self.generic_method_of(obj, (class, &g), Err(target), span))
    }

    /// That function of the value `obj`.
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
        let callee = crate::types::hir_build::used(callee);
        if let Some(sigs) = self.overloads_of_type(callee.ty) {
            let mut callee = callee;
            let (params, ret) = callee.ty.signature().expect("a function type");
            callee.ty = Ty::func_rest(params.to_vec(), ret, callee.ty.has_rest());
            return self.overload_call_value(ctx, callee, sigs, "the function", &[], args, span);
        }
        if callee.ty == Ty::Any {
            // A call of an `any` value: the function's parameters checked
            // at run time (P2002).
            self.perf(
                codes::PERF_ANY_CALL,
                "`any` value called at run time".into(),
                span,
                "give the value a type",
            );
            return self.any_call(ctx, callee, None, args, span);
        }
        if callee.ty.is_dynamic() {
            return self.report_uncallable(ctx, callee, args, span);
        }
        let Some((params, ret)) = callee.ty.signature() else {
            let generic = self.generic_function(callee.ty);
            if let Some((class, g)) = generic.map(|(c, g)| (c, g.clone())) {
                return self.generic_method_call(ctx, callee, class, g, &[], args, span);
            }
            if self.is_generic_function_type(callee.ty) {
                return self.generic_iface_call(ctx, callee, ast::CALL_METHOD, &[], args, span);
            }
            if let Some(f) = self.call_member(callee.clone()) {
                return self.call_value(ctx, f, args, span);
            }
            // (One of several generic functions: as the first is.)
            let member = callee.ty.members().into_iter();
            let mut generic = member.filter(|&m| self.generic_function(m).is_some());
            let first = generic.next().filter(|_| callee.ty.is_union());
            if let Some(f) = first.and_then(|m| self.function_type(m)) {
                let f = self.coerce(callee, f);
                return self.call_value(ctx, f, args, span);
            }
            if let Some(params) = self.union_params(callee.ty) {
                return self.call_union(ctx, callee, &params, args, span);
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
            self.check_args_only(ctx, args);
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
        } else if self.spreads_any(ctx, args) {
            // (`f(...args)` in a generic function, `F extends (...args: any[])
            // => any`: as many as `f` takes.)
            let callee = self.coerce(callee, Ty::Any);
            let result = self.any_call(ctx, callee, None, args, span);
            return match ret {
                Ty::Void | Ty::Any => result,
                _ => self.cast_dynamic(result, ret),
            };
        } else {
            self.check_args(ctx, "the function", params, args, span)
        };
        let text = self.callee_text(ctx, &callee);
        let callee = crate::types::expr::deref(callee, hir::Access::Call(text));
        mk(
            ExprKind::CallClosure {
                callee: Box::new(callee),
                args,
            },
            ret,
            span,
        )
    }

    /// Whether an array of `any` values is spread among `args`.
    fn spreads_any(&mut self, ctx: &mut FnCtx, args: &[ast::Expr]) -> bool {
        args.iter().any(|a| match &a.kind {
            ast::ExprKind::Spread(list) => {
                let ty = self.speculate(|c| c.check_expr(ctx, list, None).ty).0;
                ty == Ty::Any || ty.elem() == Some(Ty::Any)
            }
            _ => false,
        })
    }

    /// The parameters a value of `ty`, a union of function types, is called
    /// with, as in TypeScript: each one's type goes to every member that
    /// takes it (`(() => A) | ((x: T) => B)` is called with a `T`). In an
    /// instance of a generic function also parameters of different types,
    /// which the calls it is for do not mix (`emit(k: K, v: Events[K])`).
    fn union_params(&mut self, ty: Ty) -> Option<Vec<Ty>> {
        if !ty.is_union() || ty.is_nullable() {
            return None;
        }
        let mut out: Vec<Ty> = Vec::new();
        for m in ty.flat().members() {
            let (params, _) = m.signature()?;
            if m.has_rest() || m.is_structural() {
                return None;
            }
            for (i, &p) in params.iter().enumerate() {
                match out.get(i).copied() {
                    None => out.push(p),
                    Some(q) if q == p || self.can_coerce_to(q, p) => {}
                    Some(q) if self.can_coerce_to(p, q) => out[i] = p,
                    Some(_) if self.type_env.is_empty() => return None,
                    Some(_) => out[i] = Ty::Any,
                }
            }
        }
        Some(out)
    }

    /// Calls `callee`, one of several function types, with `args` for
    /// `params` ([`Self::union_params`]): as the member it is at run time.
    fn call_union(
        &mut self,
        ctx: &mut FnCtx,
        callee: hir::Expr,
        params: &[Ty],
        args: &[ast::Expr],
        span: Span,
    ) -> hir::Expr {
        let members = callee.ty.flat().members();
        let rets = members.iter().filter_map(|m| m.signature().map(|s| s.1));
        let ret = result_of_one(rets);
        let mut stmts = Vec::new();
        let f = self.bind_temp(ctx, callee, &mut stmts);
        let args = self.check_args(ctx, "the function", params, args, span);
        let args: Vec<ast::Expr> = args
            .into_iter()
            .map(|a| self.bind_temp(ctx, a, &mut stmts))
            .collect();
        let mut out: Option<hir::Expr> = None;
        for &m in members.iter().rev() {
            let (takes, r) = m.signature().expect("a function");
            let load = self.check_expr(ctx, &f, None);
            let test = mk(
                ExprKind::TypeTest {
                    expr: Box::new(load.clone()),
                    test: hir::TypeTest::FnType(m),
                },
                Ty::Bool,
                span,
            );
            let call = mk(
                ExprKind::CallClosure {
                    callee: Box::new(self.narrow_expr(load, m)),
                    args: takes
                        .iter()
                        .zip(&args)
                        .map(|(&t, a)| self.check_expr_coerce(ctx, a, t))
                        .collect(),
                },
                r,
                span,
            );
            let call = self.as_result(call, ret);
            out = Some(match out {
                None => call,
                Some(rest) => mk(
                    ExprKind::Cond {
                        cond: Box::new(test),
                        then: Box::new(call),
                        else_: Box::new(rest),
                    },
                    ret,
                    span,
                ),
            });
        }
        crate::types::hir_build::seq(stmts, out.expect("a member"), ret, span)
    }

    /// `call`, one of several of which one runs, as their result `ty`
    /// ([`result_of_one`]).
    pub(crate) fn as_result(&mut self, call: hir::Expr, ty: Ty) -> hir::Expr {
        match ty {
            Ty::Void => call,
            _ => {
                let call = self.storable(call);
                self.coerce(call, ty)
            }
        }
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
    mode: crate::types::generator::Mode,
    yield_ty: Ty,
    next_ty: Ty,
    declared: Option<Ty>,
}

impl ClosureResumable {
    /// Whether it is a generator whose return type is to be inferred.
    fn infers_generator(self) -> bool {
        self.declared.is_none() && self.mode != crate::types::generator::Mode::Async
    }
}

struct ClosureSpec<'a> {
    name: String,
    params: &'a [ast::Param],
    /// Its `name` property.
    value_name: &'a str,
    /// The parameter types seen by callers.
    param_tys: Vec<Ty>,
    /// For parameters with a default value: the type inside the function
    /// (the caller's type without the `undefined` of an omitted argument).
    defaults: Vec<Option<Ty>>,
    ret: Option<Ty>,
    stmts: &'a ast::Stmts,
    expr: Option<&'a ast::Expr>,
    boxed: HashSet<String>,
    self_name: Option<(String, Option<Ty>)>,
    /// See [`Checker::takes_groups`].
    takes_groups: bool,
    lexical_this: bool,
    /// An async, generator, or async generator closure.
    resumable: Option<ClosureResumable>,
    /// Whether its result type is `x is T`.
    predicate: bool,
    /// A function expression or an arrow function, not a declaration: one
    /// that only throws is a function of result `never`.
    is_expression: bool,
    span: Span,
}

/// Whether the result type `ret` is `x is T` or `asserts x is T`.
fn is_predicate(ret: Option<&ast::TypeExpr>) -> bool {
    matches!(ret, Some(ast::TypeExpr::Predicate(p)) if p.ty.is_some())
}

/// The `name` property of `lam`.
fn value_name(lam: &ast::Lambda) -> &str {
    let own = lam.name.as_ref().map(|n| n.name.as_str());
    written_name(own.or(lam.inferred_name.as_deref()).unwrap_or(""))
}

/// `body` after `stmts`; `to_void`: its value is not returned.
fn with_prologue(
    body: &ast::LambdaBody,
    mut stmts: Vec<ast::Stmt>,
    to_void: bool,
) -> ast::LambdaBody {
    let span = match body {
        ast::LambdaBody::Block(b) => {
            stmts.extend(b.stmts.iter().cloned());
            b.span
        }
        ast::LambdaBody::Expr(e) => {
            let span = e.span;
            let kind = if to_void {
                ast::StmtKind::Expr((**e).clone())
            } else {
                ast::StmtKind::Return(Some((**e).clone()))
            };
            stmts.push(ast::Stmt { kind, span });
            span
        }
    };
    ast::LambdaBody::Block(ast::Block {
        stmts: stmts.into(),
        span,
    })
}

/// `lam`, expected as a function of parameters `ps` the last of which is a
/// rest parameter, with its parameters from there on as the elements of one:
/// `(k, a, b) => ...` as `(k, ...[a, b]) => ...`. `None` when it has none, or
/// declares their types.
fn gather_rest(lam: &ast::Lambda, ps: &[Ty]) -> Option<ast::Lambda> {
    let fixed = ps.len().checked_sub(1)?;
    let taken = lam.params.get(fixed..).filter(|taken| !taken.is_empty())?;
    if taken[0].rest || taken.iter().any(|p| p.ty.is_some() || p.optional) {
        return None;
    }
    let span = lam.span;
    let pattern = |p: &ast::Param| {
        p.pattern.clone().unwrap_or_else(|| {
            let name = ast::ExprKind::Ident(p.name.clone());
            ast::Pattern::Target(ast::Expr { kind: name, span })
        })
    };
    let (rest, elems): (Vec<_>, Vec<_>) = taken.iter().partition(|p| p.rest);
    let elems = (elems.into_iter())
        .map(|p| {
            Some(ast::PatElem {
                key: None,
                pattern: pattern(p),
                default: p.default.clone(),
            })
        })
        .collect();
    let mut all = unused_param(fixed, span, true);
    all.pattern = Some(ast::Pattern::Array {
        elems,
        rest: rest.first().map(|p| Box::new(pattern(p))),
        span,
    });
    let mut lam = lam.clone();
    lam.params.truncate(fixed);
    lam.params.push(all);
    Some(lam)
}

/// A parameter added to a lambda that declares fewer than its type has.
fn unused_param(i: usize, span: Span, rest: bool) -> ast::Param {
    ast::Param {
        name: ast::Ident {
            name: format!("{UNUSED}{i}"),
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
) -> Vec<(crate::types::narrow::NKey, Ty)> {
    use crate::types::narrow::{Base, NKey};
    let base = match source {
        CaptureSource::Local(id) => Base::Local(id),
        CaptureSource::Capture(i) => Base::Capture(i),
    };
    // (What it knows itself, collected last, is what holds.)
    let known = parent.inherited.iter().chain(&parent.narrow);
    known
        .filter_map(|(k, &t)| match k {
            // (Not of elements at variables of the parent.)
            NKey::Field(b, path) if *b == base && !path.iter().any(|f| f.starts_with('[')) => {
                Some((NKey::Field(Base::Capture(index), path.clone()), t))
            }
            _ => None,
        })
        .collect()
}

/// `NSHS_TRACE_SPAN=<file id>:<start>`: prints how the checker came to
/// check the closure at that place, each time (a diagnostic tool, for
/// closures checked more often than their instances need).
fn trace_span(span: Span, probing: bool, spec_depth: u32) {
    thread_local!(static AT: Option<(u32, u32)> = std::env::var("NSHS_TRACE_SPAN").ok().and_then(|v| {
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
        .filter(|l| l.contains("crate::types::") && !l.starts_with("at "))
        .map(|l| l.split_once("crate::types::").map_or(l, |(_, f)| f))
        .filter(|f| !f.contains("trace_span") && !f.contains("{{closure}}"))
        .collect();
    eprintln!(
        "trace {span:?} probing={probing} speculating={spec_depth}: {}",
        frames.join(" < ")
    );
}

#[cfg(test)]
mod tests {
    use super::Refs;

    #[test]
    fn references_in_a_range() {
        let mut refs = Refs::default();
        for name in ["a", "b", "a", "c", "b"] {
            refs.insert(name);
        }
        assert!(refs.contains("c") && !refs.contains("d"));
        // (Later references do not hide the earlier ones.)
        assert!(refs.in_range(&(0..1), "a"));
        assert!(refs.in_range(&(1..2), "b"));
        assert!(refs.in_range(&(0..2), "b"));
        assert!(!refs.in_range(&(0..1), "b"));
        assert!(!refs.in_range(&(3..5), "a"));
        assert!(!refs.in_range(&(2..2), "a"));
        assert!(!refs.in_range(&(0..5), "d"));
    }
}
