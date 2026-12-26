//! Name resolution and type checking.
//!
//! [`check`] turns a parsed [`ast::Module`] into a typed [`hir::Program`].
//! The rules are the ones in the design document (sections 1.3 and 1.5):
//! integer types are built in, only lossless numeric conversions are
//! implicit, numeric literals take their type from context.

mod accessor;
mod bigint;
mod class;
mod classval;
mod closure;
mod defaults;
mod destructure;
mod enums;
mod evolve;
mod expr;
mod generator;
mod generics;
mod hirwalk;
mod iface;
mod localclass;
mod mapped;
mod namespace;
mod narrow;
mod objthis;
mod operator;
mod overload;
mod prelude;
mod proto;
mod regexp;
mod restspec;
mod resumable;
mod stdlib;
mod typeops;

use tsl_diagnostics::map::{HashMap, HashSet};

use class::ClassInfo;
use iface::IfaceInfo;
use tsl_diagnostics::{codes, Diagnostic, Diagnostics, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, GlobalId, HostFnId, HostSig, LabelId, LocalId, Ty};
use tsl_syntax::ast;

/// Type checks a module. The program is only meaningful when the returned
/// diagnostics contain no errors.
/// Host function signatures from a declaration file. Only types that host
/// functions can use are accepted: primitives, `string`, `void`, arrays and
/// unions with `null`.
pub fn host_sigs(decls: &[ast::Declared]) -> (Vec<HostSig>, Diagnostics) {
    type Classes = HashMap<(Option<String>, String), Ty>;
    fn resolve(
        t: &ast::TypeExpr,
        module: &Option<String>,
        classes: &Classes,
        diags: &mut Diagnostics,
    ) -> Option<Ty> {
        Some(match t {
            ast::TypeExpr::Named(n) => match n.name.as_str() {
                "number" | "f64" => Ty::F64,
                "f32" => Ty::F32,
                "i32" => Ty::I32,
                "i64" => Ty::I64,
                "u8" => Ty::U8,
                "boolean" => Ty::Bool,
                "string" => Ty::Str,
                "void" => Ty::Void,
                "null" => Ty::Null,
                "undefined" => Ty::Undefined,
                other if classes.contains_key(&(module.clone(), other.to_string())) => {
                    classes[&(module.clone(), other.to_string())]
                }
                other => {
                    diags.push(
                        Diagnostic::error(
                            codes::UNKNOWN_TYPE,
                            format!("`{other}` cannot be used in a host function declaration"),
                        )
                        .with_span(n.span),
                    );
                    return None;
                }
            },
            ast::TypeExpr::Array(e, _) => Ty::array(resolve(e, module, classes, diags)?),
            ast::TypeExpr::ReadonlyArray(e, _) => {
                Ty::readonly_array(resolve(e, module, classes, diags)?)
            }
            ast::TypeExpr::Func {
                params, ret, rest, ..
            } => {
                let mut ps = Vec::new();
                for p in params {
                    ps.push(resolve(p, module, classes, diags)?);
                }
                Ty::func_rest(ps, resolve(ret, module, classes, diags)?, *rest)
            }
            ast::TypeExpr::Union(members, _) => {
                let mut tys = Vec::new();
                for m in members {
                    tys.push(resolve(m, module, classes, diags)?);
                }
                Ty::union(tys)
            }
            other => {
                diags.push(
                    Diagnostic::error(
                        codes::UNKNOWN_TYPE,
                        "this type cannot be used in a host function declaration",
                    )
                    .with_span(other.span()),
                );
                return None;
            }
        })
    }
    fn params(
        ps: &[ast::Param],
        module: &Option<String>,
        classes: &Classes,
        diags: &mut Diagnostics,
    ) -> Option<Vec<Ty>> {
        let mut out = Vec::new();
        for p in ps {
            let Some(t) = &p.ty else {
                diags.push(
                    Diagnostic::error(codes::IMPLICIT_ANY, "parameters need a type")
                        .with_span(p.span),
                );
                return None;
            };
            let t = resolve(t, module, classes, diags)?;
            out.push(if p.optional {
                Ty::union([t, Ty::Undefined])
            } else {
                t
            });
        }
        Some(out)
    }
    let mut diags = Diagnostics::new();
    let mut sigs = Vec::new();
    // Class types first, so that signatures can mention any class.
    let mut classes = Classes::default();
    for d in decls {
        if let ast::Declared::Class(c) = d {
            classes.insert(
                (c.module.clone(), c.name.name.clone()),
                Ty::new_class(&c.name.name),
            );
        }
    }
    for d in decls {
        match d {
            ast::Declared::Class(c) => {
                let ty = classes[&(c.module.clone(), c.name.name.clone())];
                let index = sigs.len() as u32;
                sigs.push(HostSig {
                    module: c.module.clone(),
                    name: c.name.name.clone(),
                    kind: hir::HostKind::Class,
                    params: Vec::new(),
                    ret: ty,
                    allowed_importers: None,
                    prim: None,
                });
                if let Some(ps) = &c.ctor {
                    if let Some(ps) = params(ps, &c.module, &classes, &mut diags) {
                        sigs.push(HostSig {
                            module: c.module.clone(),
                            name: "constructor".into(),
                            kind: hir::HostKind::Constructor(index),
                            params: ps,
                            ret: ty,
                            allowed_importers: None,
                            prim: None,
                        });
                    }
                }
                for m in &c.methods {
                    let Some(ps) = params(&m.params, &c.module, &classes, &mut diags) else {
                        continue;
                    };
                    let Some(ret) = resolve(&m.ret, &c.module, &classes, &mut diags) else {
                        continue;
                    };
                    let mut all = vec![ty];
                    all.extend(ps);
                    sigs.push(HostSig {
                        module: c.module.clone(),
                        name: m.name.name.clone(),
                        kind: hir::HostKind::Method(index),
                        params: all,
                        ret,
                        allowed_importers: None,
                        prim: None,
                    });
                }
            }
            ast::Declared::Fn(f) => {
                let Some(ps) = params(&f.params, &f.module, &classes, &mut diags) else {
                    continue;
                };
                // `Promise<T>`: an async host function.
                let (ret_te, kind) = match &f.ret {
                    ast::TypeExpr::Generic { name, args, .. }
                        if name.name == "Promise" && args.len() == 1 =>
                    {
                        (&args[0], hir::HostKind::AsyncFunction)
                    }
                    t => (t, hir::HostKind::Function),
                };
                let Some(ret) = resolve(ret_te, &f.module, &classes, &mut diags) else {
                    continue;
                };
                sigs.push(HostSig {
                    module: f.module.clone(),
                    name: f.name.name.clone(),
                    kind,
                    params: ps,
                    ret,
                    allowed_importers: None,
                    prim: None,
                });
            }
        }
    }
    (sigs, diags)
}

/// When an object literal constant notes the layout it would need for what
/// it is used as (`note_literal_layout`), for the next check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NoteLayouts {
    Never,
    /// When it does not convert.
    Failing,
    /// Also when it would convert only by having its properties read by
    /// name, which is slower: left unconverted.
    ByName,
}

/// Modules with more items are checked again for literal layouts only when
/// constants do not convert without them, not to make reads faster: the
/// second check takes as long as the first.
const LARGE_MODULE: usize = 2_000;

pub fn check(module: &ast::Module, hosts: &[HostSig]) -> (hir::Program, Diagnostics) {
    let note = if module.items.len() > LARGE_MODULE {
        NoteLayouts::Failing
    } else {
        NoteLayouts::ByName
    };
    if timing_on() {
        eprintln!("timing   check: {} items", module.items.len());
    }
    let (program, diags, found) = check_with(module, hosts, HashMap::default(), note);
    // Object literal constants used as an interface they do not convert to
    // (`const o = { width: 1 }; open(o)` for `width?: number | null`): checked
    // again created in the layout of that interface, when that removes
    // errors without adding any (see `literal_layouts`).
    let noted = !found.is_empty();
    let hints = literal_layouts(found);
    if !noted || !diags.has_errors() {
        return (finish(program), diags);
    }
    if std::env::var_os("TSL_TIMINGS").is_some() {
        let errors: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == tsl_diagnostics::Severity::Error)
            .collect();
        eprintln!(
            "timing   check again for literal layouts: {} errors, {} hints",
            errors.len(),
            hints.len()
        );
        for d in errors.iter().take(10) {
            eprintln!("timing     error {} {} at {:?}", d.code, d.message, d.span);
        }
    }
    let chosen = |n: u32| {
        if timing_on() {
            eprintln!("timing   check: pass {n} chosen");
        }
    };
    // (The constants without a layout then read by name what they lack,
    // the first check having left that to the layouts.)
    if hints.is_empty() {
        let (program4, diags4, _) =
            check_with(module, hosts, HashMap::default(), NoteLayouts::Never);
        if layouts_help(&diags, &diags4) {
            chosen(4);
            return (finish(program4), diags4);
        }
        chosen(1);
        return (finish(program), diags);
    }
    let (program2, diags2, _) = check_with(module, hosts, hints.clone(), NoteLayouts::Never);
    if layouts_help(&diags, &diags2) {
        chosen(2);
        return (finish(program2), diags2);
    }
    drop(program2);
    // Then the layouts of the files where they removed errors without
    // adding any (one constant's layout adding errors does not keep another
    // file's from removing some).
    use tsl_diagnostics::map::{HashMap as Map, HashSet};
    let errors = |d: &Diagnostics| {
        let mut per: Map<tsl_diagnostics::FileId, usize> = Map::default();
        for x in d
            .iter()
            .filter(|x| x.severity == tsl_diagnostics::Severity::Error)
        {
            if let Some(s) = x.span {
                *per.entry(s.file).or_default() += 1;
            }
        }
        per
    };
    let before: HashSet<_> = diags.iter().map(|d| (d.code, d.span)).collect();
    let added: HashSet<_> = diags2
        .iter()
        .filter(|d| {
            d.severity == tsl_diagnostics::Severity::Error && !before.contains(&(d.code, d.span))
        })
        .filter_map(|d| d.span.map(|s| s.file))
        .collect();
    if timing_on() {
        for d in diags2.iter().filter(|d| {
            d.severity == tsl_diagnostics::Severity::Error && !before.contains(&(d.code, d.span))
        }) {
            eprintln!(
                "timing     added error {} {} at {:?}",
                d.code, d.message, d.span
            );
        }
        for (s, n) in &hints {
            eprintln!("timing     hint {n} at {s:?}");
        }
    }
    let (e1, e2) = (errors(&diags), errors(&diags2));
    let kept: HashMap<Span, String> = hints
        .iter()
        .filter(|(s, _)| {
            !added.contains(&s.file)
                && e2.get(&s.file).copied().unwrap_or(0) < e1.get(&s.file).copied().unwrap_or(0)
        })
        .map(|(s, n)| (*s, n.clone()))
        .collect();
    if !kept.is_empty() && kept.len() < hints.len() {
        let (program3, diags3, _) = check_with(module, hosts, kept, NoteLayouts::Never);
        if layouts_help(&diags, &diags3) {
            chosen(3);
            return (finish(program3), diags3);
        }
    }
    // Then none: the constants read by name what they lack.
    let (program4, diags4, _) = check_with(module, hosts, HashMap::default(), NoteLayouts::Never);
    if layouts_help(&diags, &diags4) {
        chosen(4);
        return (finish(program4), diags4);
    }
    chosen(1);
    (finish(program), diags)
}

/// Whether the diagnostics of a check with literal layouts (`after`) have
/// fewer errors than those without (`before`) and none at a new place.
fn layouts_help(before: &Diagnostics, after: &Diagnostics) -> bool {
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
fn literal_layouts(found: Vec<(Span, String)>) -> HashMap<Span, String> {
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
fn object_literal_init(init: &ast::Expr) -> Option<&ast::Expr> {
    match &init.kind {
        ast::ExprKind::Object(_) | ast::ExprKind::ObjectComputed(_) => Some(init),
        ast::ExprKind::ConstAssert(inner) => object_literal_init(inner),
        _ => None,
    }
}

fn check_with<'a>(
    module: &'a ast::Module,
    hosts: &[HostSig],
    hints: HashMap<Span, String>,
    note_layouts: NoteLayouts,
) -> (Checker<'a>, Diagnostics, Vec<(Span, String)>) {
    // (`TSL_TIMINGS`: how long the phases and the slowest functions took.)
    let timing = std::env::var_os("TSL_TIMINGS").is_some();
    let mut lap = std::time::Instant::now();
    let mut phase = |name: &str| {
        if timing {
            eprintln!(
                "timing   check {name}: {:.1} ms",
                lap.elapsed().as_secs_f64() * 1000.0
            );
            lap = std::time::Instant::now();
        }
    };
    let mut c = Checker::new(module, hosts);
    c.layout_hints = hints;
    c.note_layouts = note_layouts;
    phase("new");
    c.collect();
    phase("collect");
    c.check_field_initializers();
    phase("field initializers");
    c.check_implements();
    phase("implements");
    c.check_init();
    phase("init");
    // Checking can create new instances of generic functions and classes,
    // and of generic methods implementing generic interface methods.
    let mut slowest: Vec<(std::time::Duration, String)> = Vec::new();
    let mut i = 0;
    loop {
        while i < c.funcs.len() {
            let started = timing.then(std::time::Instant::now);
            c.ensure_checked(FuncId(i as u32), None);
            if let Some(started) = started {
                slowest.push((started.elapsed(), c.funcs[i].name.clone()));
            }
            i += 1;
        }
        let generics = c.instantiate_iface_generics();
        let builtins = c.instantiate_builtin_impls();
        if !generics && !builtins {
            break;
        }
    }
    phase("bodies");
    if timing {
        eprintln!(
            "timing   check: {} functions, {} classes, {} interfaces",
            c.funcs.len(),
            c.classes.len(),
            c.ifaces.len()
        );
        slowest.sort_by_key(|s| std::cmp::Reverse(s.0));
        for (d, name) in slowest.iter().take(10) {
            eprintln!("timing     {:.1} ms {name}", d.as_secs_f64() * 1000.0);
        }
        // The functions by name without type arguments: what instances of
        // generics make most of them.
        let mut by_base: HashMap<&str, (usize, usize)> = HashMap::default();
        let mut lambda_spans: HashMap<Span, usize> = HashMap::default();
        type Sig = (Vec<Ty>, Option<Ty>);
        let mut lambda_sigs: HashMap<Span, HashSet<Sig>> = HashMap::default();
        for f in &c.funcs {
            let base = match f.name.find('<') {
                Some(0) => f.name.find('>').map_or(&f.name[..], |e| &f.name[..=e]),
                Some(i) => &f.name[..i],
                None => &f.name[..],
            };
            let e = by_base.entry(base).or_default();
            e.0 += 1;
            e.1 += usize::from(f.hir.is_some());
            if base == "<lambda>" {
                if let Some(h) = &f.hir {
                    *lambda_spans.entry(h.span).or_default() += 1;
                    lambda_sigs
                        .entry(h.span)
                        .or_default()
                        .insert((f.params.clone(), f.ret));
                }
            }
        }
        let mut spans: Vec<_> = lambda_spans.iter().collect();
        spans.sort_by(|a, b| b.1.cmp(a.1));
        eprintln!(
            "timing   check: {} lambdas with bodies at {} places; most at one:",
            lambda_spans.values().sum::<usize>(),
            lambda_spans.len()
        );
        for (span, n) in spans.iter().take(15) {
            let sigs = &lambda_sigs[*span];
            eprintln!("timing     {n} ({} signatures) at {span:?}", sigs.len());
        }
        let mut by_base: Vec<_> = by_base.into_iter().collect();
        by_base.sort_by_key(|b| std::cmp::Reverse(b.1 .0));
        let checked = c.funcs.iter().filter(|f| f.hir.is_some()).count();
        eprintln!("timing   check: {checked} functions with bodies, by name:");
        for (base, (n, with_body)) in by_base.iter().take(40) {
            eprintln!("timing     {n} ({with_body} with bodies) {base}");
        }
        prof_report();
    }
    c.build_override_thunks();
    phase("override thunks");
    // Without promises there is nothing for the host to run.
    if !c.classes.iter().any(|k| k.name.starts_with("Promise<")) {
        for f in c.funcs.iter_mut().filter(|f| f.name == "__runMicrotasks") {
            f.exported = false;
        }
    }
    let mut diags = std::mem::take(&mut c.diags);
    for d in std::mem::take(&mut c.body_diags) {
        diags.push(d);
    }
    // Uses of a name whose import failed (reported there; some uses are
    // checked before the imports are reported).
    if !c.failed_imports.is_empty() {
        diags.retain(|d| {
            if !matches!(
                d.code,
                codes::UNKNOWN_TYPE
                    | codes::UNRESOLVED_NAME
                    | codes::NOT_A_CLASS
                    | codes::UNINITIALIZED
            ) {
                return true;
            }
            let (Some(span), Some(name)) = (d.span, d.message.split('`').nth(1)) else {
                return true;
            };
            !c.failed_imports.contains(&(span.file, name.to_string()))
        });
    }
    diags.sort();
    // Instances of generics may report the same problem more than once.
    diags.dedup();
    let found = std::mem::take(&mut c.found_layouts);
    (c, diags, found)
}

/// The program of a check (only that of the check `check` keeps: the
/// interfaces' itables cost as much as checking the bodies).
fn finish(c: Checker) -> hir::Program {
    let started = std::time::Instant::now();
    let program = c.finish();
    if timing_on() {
        eprintln!(
            "timing   check finish: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        prof_report();
    }
    program
}

use tsl_diagnostics::timing::{
    add as prof_add, enabled as timing_on, part as prof, report as timing_report,
};

/// Prints and clears the times of `prof`.
fn prof_report() {
    timing_report("    ");
}

/// The importer name of the prelude, for `HostSig::allowed_importers`.
pub const PRELUDE_IMPORTER: &str = "<prelude>";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Binding {
    Local {
        id: LocalId,
        mutable: bool,
    },
    Global {
        id: GlobalId,
        mutable: bool,
    },
    Func(FuncId),
    Host(HostFnId),
    /// A host class: the index of its `HostKind::Class` entry.
    HostClass(HostFnId),
    /// Index into `Checker::classes`.
    Class(usize),
    /// Index into `Checker::ifaces`.
    Interface(usize),
    /// A type alias (module item index).
    Alias(usize),
    /// Index into `Checker::enums`.
    Enum(usize),
    /// Index into `Module::namespaces`.
    Namespace(usize),
    /// A host module imported as a namespace (`import * as M from "fs"`
    /// or `import M from "fs"`): index into `Checker::host_namespaces`.
    HostNamespace(usize),
    /// Inside a closure: captured variable `index`.
    Captured(u32),
    /// Inside a named function expression or nested function: the
    /// function itself (the closure object, local 0).
    SelfFn,
}

/// Where a function's body comes from.
#[derive(Debug, Clone, Copy)]
enum FuncSource {
    /// Calls `target` with the first `provided` arguments, computing the
    /// omitted ones from their defaults (see `defaults`).
    /// The default values are those declared by `from` (`target` itself,
    /// or the method it overrides when it declares none).
    Defaults {
        target: FuncId,
        provided: usize,
        from: FuncId,
    },
    /// A top-level function (module item index).
    Function(usize),
    /// A method of a class (class index, index in its declaration).
    Method { class: usize, method: usize },
    /// The constructor of a class (explicit or implicit).
    Ctor { class: usize },
    /// An abstract method; its HIR stub is built when declared.
    Abstract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckState {
    Pending,
    InProgress,
    Done,
}

/// A function the checker builds itself (adapters, thunks, companion
/// methods): already checked, with no source of its own.
pub(crate) struct SynthFunc {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Option<Ty>,
    pub hir: Option<hir::Function>,
    pub this_class: Option<usize>,
    pub class_scope: Option<usize>,
}

/// The body of a function that returns the value of `call` (of type `ret`).
pub(crate) fn return_call(call: hir::Expr, ret: Ty) -> Vec<hir::Stmt> {
    if ret == Ty::Void {
        vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
    } else {
        vec![hir::Stmt::Return(Some(call))]
    }
}

struct FuncInfo {
    name: String,
    source: FuncSource,
    /// Parameter types, without `this`.
    params: Vec<Ty>,
    /// Declared or inferred return type; `None` until inferred.
    ret: Option<Ty>,
    state: CheckState,
    hir: Option<hir::Function>,
    exported: bool,
    /// For methods and constructors: the class of `this` (its first
    /// parameter).
    this_class: Option<usize>,
    /// The class whose body contains the function (for access checks).
    class_scope: Option<usize>,
    /// Non-empty for generic function templates (which are not checked
    /// themselves; see `generics`).
    type_params: Vec<ast::TypeParam>,
    /// Type parameter bindings of an instance of a generic function or of
    /// a method of a generic class instance.
    type_args: Vec<(String, Ty)>,
}

struct GlobalInfo {
    name: String,
    ty: Option<Ty>,
    span: Span,
    /// Declared without a value (`let x: T;`): reads of a non-null
    /// reference check that it was assigned.
    maybe_unset: bool,
}

/// Resolved type predicate (`x is T`, `asserts x is T`, `asserts cond`).
#[derive(Clone, Debug)]
pub(crate) struct ResolvedPredicate {
    /// Index of the parameter being narrowed (`usize::MAX` for `this`).
    pub param_index: usize,
    /// `None` for `asserts cond`.
    pub target: Option<Ty>,
    pub asserts: bool,
}

/// A table that knows whether it was borrowed to change since its flag was
/// last cleared.
#[derive(Debug, Default)]
struct Tracked<T> {
    table: T,
    changed: bool,
}

impl<T> std::ops::Deref for Tracked<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.table
    }
}

impl<T> std::ops::DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.changed = true;
        &mut self.table
    }
}

struct Checker<'a> {
    /// Whether the expression being checked is inside a loop (for
    /// performance warnings).
    in_loop: bool,
    /// Set for the next `check_expr` (a `const` initializer): its result
    /// keeps a literal type.
    pub(crate) keep_literals: bool,
    /// Depth of aliased conditions being expanded (see `cond_facts`).
    pub(crate) alias_depth: u32,
    /// Whether the expression being checked keeps a literal type (the
    /// branches of a conditional and the end of an optional chain keep
    /// theirs).
    pub(crate) literal_ctx: bool,
    module: &'a ast::Module,
    hosts: Vec<HostSig>,
    diags: Diagnostics,
    funcs: Vec<FuncInfo>,
    classes: Vec<ClassInfo>,
    /// `classes` by their types' class ids, for [`Checker::class_index`]:
    /// the first class of each id, filled up to `classes.len()` when asked
    /// (classes are only ever appended).
    class_ids: std::cell::RefCell<(usize, HashMap<hir::ClassUid, usize>)>,
    /// `classes` by the names of their fields.
    class_fields: std::cell::RefCell<class::ClassFields>,
    ifaces: Vec<IfaceInfo>,
    /// `ifaces` by type, for [`Checker::iface_index`], as `class_ids`.
    iface_ids: std::cell::RefCell<(usize, HashMap<Ty, usize>)>,
    /// Resolved type aliases by module item index.
    aliases: HashMap<usize, Ty>,
    resolving_aliases: Vec<usize>,
    /// Object type aliases that refer to themselves: the interface each
    /// stands for (see `iface::resolve_alias`).
    recursive_aliases: HashMap<usize, usize>,
    /// Union aliases that refer to themselves: their reserved types.
    recursive_unions: HashMap<usize, Ty>,
    /// The namespaces anonymous interfaces (object types with methods) are
    /// written in.
    anon_iface_ns: HashMap<usize, String>,
    /// Types that share their name with a value (`interface Buffer` and
    /// `var Buffer`, `type Easing` and `const Easing`), by the key of the
    /// value in `module_scope`.
    type_scope: Tracked<HashMap<String, Binding>>,
    /// Set while looking a name up as a type (see `type_get`).
    type_lookup: std::cell::Cell<bool>,
    /// Object literal constants given the layout of the interface they are
    /// used as (see `literal_layouts`): the statement's span and the
    /// interface's qualified name.
    layout_hints: HashMap<Span, String>,
    /// Which object literal constants note the layout they would need.
    note_layouts: NoteLayouts,
    /// The pairs of types `open_fit` is checking (assumed to fit inside).
    open_fit_assumed: Vec<(Ty, Ty)>,
    /// The constants an object literal constant (by its declaration's
    /// place) spreads (`{ ...base, nodes: … }`), by name.
    literal_spreads: HashMap<Span, Vec<String>>,
    /// The layouts the object literal constants of this check would need
    /// (from the values that did not convert where they are used).
    found_layouts: Vec<(Span, String)>,
    /// Module-level object literal constants: their statements' spans.
    literal_globals: HashMap<GlobalId, Span>,
    /// Top-level `const` destructuring (item index): the module variables
    /// of its names, given their values once destructured.
    pattern_globals: HashMap<usize, Vec<(String, GlobalId)>>,
    /// Set by `check_maybe_missing` for the expression it checks: a read
    /// there may give `undefined` (see `match_missing_ok`).
    missing_ok: bool,
    /// For the index expression being checked: set when `missing_ok` was.
    index_missing_ok: bool,
    /// For the identifier being checked: set when `missing_ok` was (a
    /// variable closures assign is then read as declared, unchecked).
    ident_missing_ok: bool,
    /// For the property or index read being checked: set when
    /// `missing_ok` was (a dictionary entry is then `T | undefined`,
    /// elsewhere `T`, a `TypeError` when missing).
    dict_missing_ok: bool,
    /// Set for an inferred function result: a fresh union of literals is
    /// kept (see `check_expr`).
    keep_literal_unions: bool,
    /// The length of the tuple the next arrow function without an expected
    /// result type returns when its body is an array literal of that many
    /// elements (see `infer_call_inner`).
    tuple_ret_hint: Option<usize>,
    /// Set while an argument is checked to infer a type parameter whose
    /// constraint is primitive (`T extends string`): literal types are kept
    /// (also inside object and array literals, not in lambda bodies), as
    /// TypeScript infers `T` as a union of literals there.
    infer_literals: bool,
    /// For the index access being checked: a group of a regular expression
    /// match read where `undefined` is expected gives `string | undefined`
    /// (elsewhere a missing group throws a `TypeError`).
    match_missing_ok: bool,
    /// The same for instances of generic aliases (`type S<T> = T | S<T>[]`).
    recursive_generic_unions: HashMap<(usize, Vec<Ty>), Ty>,
    /// Interface-like types accessed dynamically (`hir::IfaceId` order).
    used_ifaces: Vec<Ty>,
    /// `used_ifaces` by type (their ids).
    used_iface_ids: HashMap<Ty, u32>,
    /// Interface types an `as` gave to objects without all of their
    /// members (design doc 11.17; see `hir::Iface::open`).
    opened_ifaces: Vec<Ty>,
    /// Interfaces opened by synthesized functions that are cached
    /// (`any_to_callable`): a speculation's undo of `opened_ifaces` keeps
    /// them, as the cached function stays.
    sticky_opened: HashSet<Ty>,
    /// Anonymous classes of object literal shapes.
    shape_classes: HashMap<Ty, usize>,
    /// Static types described for the runtime library
    /// (`hir::Program::types`), and their indices by type.
    types: Vec<hir::TypeDesc>,
    type_descs: HashMap<Ty, u32>,
    /// Interned constructor type interfaces (`[abstract] new (...) => R`).
    ctor_ifaces: HashMap<(Vec<Ty>, Ty, bool, bool), Ty>,
    /// `typeof C` structural interfaces, by class index.
    class_typeofs: HashMap<usize, Ty>,
    /// Companion class & singleton global for classes used as values.
    class_values: HashMap<usize, (usize, GlobalId)>,
    /// The resolved non-generic overload signatures of functions/methods.
    overloads: HashMap<FuncId, Vec<overload::Overload>>,
    /// Non-generic functions/methods whose overload signatures contain type
    /// parameters: `(outer_type_env, overload_sigs)`.
    generic_overloads: HashMap<FuncId, overload::GenericOverloads>,
    /// Type predicates (`x is T` / `asserts x is T` / `asserts cond`) on
    /// functions and methods.
    predicates: HashMap<FuncId, ResolvedPredicate>,
    /// Type predicates on `const` module-level arrow/function values.
    global_predicates: HashMap<GlobalId, ResolvedPredicate>,
    /// Functions without a return type called recursively while being
    /// checked: their calls have type `never` on the first pass, which
    /// infers the return type from the other `return`s; the body is then
    /// checked again with it.
    rec_guess: HashSet<FuncId>,
    /// Nesting of `speculate`.
    spec_depth: u32,
    /// Lambdas whose `void` return type is their context's (see
    /// `FnCtx::void_from_context`).
    contextual_void: HashSet<Span>,
    /// Diagnostics of function bodies checked while speculating: theirs,
    /// whatever the speculation's outcome (or that of a trial undone by
    /// truncating the diagnostics), reported with the others at the end.
    body_diags: Vec<tsl_diagnostics::Diagnostic>,
    /// While declaring a function's signature: the functions whose
    /// result `typeof` needs inferred (their bodies are checked later,
    /// see `late_sigs`).
    typeof_waits: Option<Vec<FuncId>>,
    /// While declaring a function's signature: whether `typeof` named a
    /// function of the module declared after it (resolved again once all
    /// are declared, see `late_sigs`).
    typeof_later: bool,
    /// Functions whose signatures name `typeof` of a function without a
    /// declared result: resolved during module initialization before item
    /// `ready` (after the module variables those bodies use).
    late_sigs: Vec<(FuncId, usize, usize)>,
    /// Versions of functions with a rest parameter for a number of
    /// arguments, by function and number (`None`: not possible; see
    /// `restspec`).
    rest_specs: HashMap<(FuncId, usize), Option<FuncId>>,
    /// The functions converting an `any` value to a type with function
    /// members (see `any_to_callable`), by type.
    any_casts: HashMap<Ty, FuncId>,
    /// The number of rest arguments of such versions.
    rest_arity: HashMap<FuncId, usize>,
    /// See `hir::Program::rest_methods`.
    rest_methods: Vec<FuncId>,
    /// Imports of functions of native modules the prelude declares
    /// (`FnDecl::native`): the qualified local name and the declaration's
    /// item, bound once the functions are declared.
    native_imports: Vec<(ast::Ident, usize)>,
    /// Methods added to built-in prototypes (`FnDecl::proto`), by
    /// constructor name and method name.
    proto_methods: HashMap<(String, String), FuncId>,
    /// Built-in types (strings, arrays) whose values were converted to an
    /// interface: the type, the interface and where that happened first
    /// (see `Checker::builtin_mismatch`).
    builtin_impls: Vec<(Ty, Ty, Span)>,
    /// Arrays used as arrays of other element types (`Dog[]` as `readonly
    /// Animal[]`): the value keeps its own runtime type, which needs the
    /// itables of the type it is used as.
    array_upcasts: Vec<(Ty, Ty)>,
    /// Functions checked while a guess was in use (with their return type
    /// before), to be checked again once it is replaced.
    guess_dependents: Vec<(FuncId, Option<Ty>)>,
    /// Contexts of the functions enclosing the closure being checked.
    outer: Vec<FnCtx>,
    /// Adapters that make top-level and host functions usable as values.
    adapters: HashMap<(u8, u32), FuncId>,
    /// Bound type parameters, innermost last.
    type_env: Vec<HashMap<String, Ty>>,
    /// The expected type of the call being checked, by its span: type
    /// arguments not inferred from the arguments are inferred from it.
    pub(crate) call_expected: Option<(Span, Ty)>,
    /// Where instances of the prelude's generics were first needed in user
    /// code: their diagnostics are reported there.
    inst_sites: HashMap<FuncId, Span>,
    /// The user-code site of the prelude instance being checked.
    site: Option<Span>,
    /// Current nesting/chain depth of generic monomorphization.
    inst_depth: u32,
    /// Instantiation chain depth recorded for each monomorphized
    /// function/method.
    func_inst_depth: HashMap<FuncId, u32>,
    /// Instantiation chain depth recorded for each monomorphized class.
    class_inst_depth: HashMap<usize, u32>,
    /// Active `(item_index, type_args)` generic type aliases being expanded.
    resolving_generic_aliases: Vec<(usize, Vec<Ty>)>,
    /// The types of the local variables visible where a type annotation
    /// with `typeof x` is being resolved.
    typeof_locals: HashMap<String, Ty>,
    /// Module variables whose type is being inferred for `typeof`.
    typeof_pending: HashSet<GlobalId>,
    /// The types of module variables found before their declarations are
    /// checked (see `global_type_on_demand`).
    on_demand_types: HashMap<GlobalId, Ty>,
    fn_instances: HashMap<(FuncId, Vec<Ty>), FuncId>,
    /// Functions filling in omitted arguments, by (function, number of
    /// arguments given).
    default_fillers: HashMap<(FuncId, usize, FuncId), FuncId>,
    /// Fillers whose last given argument may be `undefined`, which gives
    /// that parameter its default value (`f(o?.x)` for `x = 1`), by key
    /// as for `default_fillers`.
    maybe_fillers: HashMap<(FuncId, usize, FuncId), FuncId>,
    /// Counter for the names of temporaries (see `destructure`).
    temps: u32,
    /// Names of all accessor properties (`get x()` / `set x(v)`).
    accessor_names: HashSet<String>,
    /// Synthesized getter/setter thunks for plain fields implementing
    /// accessor-backed interface properties or abstract properties.
    field_accessor_thunks: HashMap<(usize, String, bool), FuncId>,
    /// The `length` accessors of built-in values used as interface values,
    /// by type and whether it is the setter (`proto::length_thunk`).
    length_thunks: HashMap<(Ty, bool), FuncId>,
    /// Itable entries for class methods with fewer parameters than the
    /// interface method, by class method and interface parameter count.
    fewer_params_thunks: HashMap<(FuncId, usize), FuncId>,
    /// Overrides with another signature than the method they override
    /// (see `class::OverrideThunk`); their bodies are built after checking.
    override_thunks: Vec<class::OverrideThunk>,
    /// Synthesized getter thunks for optional interface methods implemented
    /// by real class methods or omitted (`undefined`).
    opt_method_thunks: HashMap<(usize, String, Ty), FuncId>,
    /// By class, the names of its fields and methods (see `itable_classes`).
    class_member_names: HashMap<usize, Vec<String>>,
    /// Whether class fields' types fit interface members' (`field_type_fits`),
    /// kept once the program is checked.
    field_fits: Option<HashMap<(Ty, Ty, iface::FieldUse), bool>>,
    /// Whether mismatches with interfaces are found without their message.
    quiet_mismatch: bool,
    /// The function types [`Checker::fn_field_converts`] is trying (a
    /// signature naming the interface being matched stops there).
    fn_field_trials: Vec<(Ty, Ty)>,
    enums: Vec<enums::EnumInfo>,
    /// The namespace of the code being checked (see `namespace`).
    ns: String,
    /// Classes declared in the function being checked.
    local_types: Vec<(String, Binding)>,
    /// The variables captured by local classes (see `localclass`).
    class_captures: HashMap<usize, Vec<localclass::ClassCapture>>,
    /// Literal values of properties declared with literal types, by
    /// object type and property (see `typeops`).
    discriminants: HashMap<(Ty, String), Vec<hir::Const>>,
    /// Compile-time constant values of `const` globals (for computed property
    /// keys).
    const_globals: HashMap<GlobalId, hir::Const>,
    /// The keys being mapped over in mapped types: parameter, key.
    mapped_keys: Vec<(String, String)>,
    /// Imports and export lists / re-exports of TS files, linked once the
    /// referenced names are declared; with the names already linked.
    ts_imports: Vec<ast::ImportDecl>,
    ts_exports: Vec<ast::ExportDecl>,
    linked_imports: HashSet<(String, String)>,
    /// Imported host modules bound as namespaces (`import * as M from
    /// "fs"`).
    host_namespaces: Vec<String>,
    /// Explicit export bindings of a module (`(module_ns, exported_name)`):
    /// `export { a as b }`, `export { ... } from`, `export * [as ns] from`.
    module_exports: Tracked<HashMap<(String, String), Binding>>,
    /// Qualified names in `module_scope` that came from `import` statements
    /// (not re-exported by `export *` unless explicitly exported).
    imported_locals: HashSet<String>,
    /// Names whose import failed (reported once, as TypeScript, which
    /// types them `any`): by file, bound to an error value and type so
    /// that their uses report nothing more.
    failed_imports: HashSet<(tsl_diagnostics::FileId, String)>,
    /// While checking the arguments of a call of an error value (whose
    /// parameters are unknown): lambdas' parameters typed as errors.
    error_args: u32,
    bound_methods: accessor::BoundMethods,
    /// Instances of generic methods by (class, method index, type
    /// arguments).
    method_instances: HashMap<(usize, usize, Vec<Ty>), FuncId>,
    class_instances: HashMap<(usize, Vec<Ty>), usize>,
    iface_instances: HashMap<(usize, Vec<Ty>), Ty>,
    alias_instances: HashMap<(usize, Vec<Ty>), Ty>,
    globals: Vec<GlobalInfo>,
    /// Maps a top-level `StmtKind::Let` module item index to its `GlobalId`.
    let_globals: HashMap<usize, GlobalId>,
    /// Module variables declared with `var` (readable before their
    /// declaration runs, as `undefined`, when their type is written).
    var_globals: HashSet<GlobalId>,
    module_scope: Tracked<HashMap<String, Binding>>,
    /// Top-level names bound in `module_scope` by prelude declarations
    /// (user declarations may shadow them; see `declare_module_name`).
    pub(crate) prelude_names: HashSet<String>,
    /// Interfaces declared by the prelude (see `namespace::PRELUDE_NS`).
    pub(crate) prelude_ifaces: HashSet<usize>,
    /// Interfaces declared in global declaration files (see
    /// `declare_interface`).
    pub(crate) global_file_ifaces: HashSet<usize>,
    /// Set while `implicit_open` must not apply (see `check_expr_coerce`).
    pub(crate) no_implicit_open: bool,
    /// Matching objects to interfaces for a conversion or an itable (see
    /// `conversion_mismatch`).
    pub(crate) absent_ok: bool,
    /// The (value, property) type pairs `by_name_fits_deep` is checking
    /// (a recursive type fits where it recurs).
    pub(crate) by_name_stack: Vec<(Ty, Ty)>,
    /// Functions, classes and enums merged with a namespace of the same
    /// name (`function f() {}` + `namespace f { ... }`): the namespace's
    /// index in `Module::namespaces`.
    pub(crate) ns_merges: Vec<(Binding, usize)>,
    init: Option<hir::Function>,
    next_label: u32,
}

#[derive(Clone)]
struct Label {
    name: Option<String>,
    id: LabelId,
    is_loop: bool,
    /// A `switch`: an unlabeled `break` leaves it.
    is_switch: bool,
}

#[derive(Clone)]
enum RetMode {
    Known(Ty),
    Infer(Option<Ty>),
}

/// Per-function checking state.
#[derive(Clone)]
struct FnCtx {
    locals: Vec<hir::Local>,
    scopes: Vec<HashMap<String, Binding>>,
    ret: RetMode,
    labels: Vec<Label>,
    /// Labels written just before the next loop, e.g. `outer: for (...)`.
    pending_labels: Vec<String>,
    /// `for (const k in d)` over a dictionary local `d`: `(d, "k")`, so
    /// `d[k]` in the body is the value type (as in tsc), not `| undefined`.
    dict_keys: Vec<(hir::Place, String)>,
    /// True while checking module-level statements of the init function.
    is_init: bool,
    /// Globals whose declaration has been checked (for use-before-declare).
    declared_globals: Vec<bool>,
    /// The class of `this` (local 0), if any.
    this_class: Option<usize>,
    /// The class whose body is being checked (for access checks).
    class_scope: Option<usize>,
    /// Checking a constructor body.
    in_ctor: bool,
    /// Scope depth of the constructor's top-level statements.
    ctor_body_depth: usize,
    /// In a derived constructor: the field setup to emit right after
    /// `super(...)`; `None` once `super` has been called.
    pending_setup: Option<Vec<hir::Stmt>>,
    /// Checking a closure (local 0 is the closure object).
    is_lambda: bool,
    /// An arrow function: `this` is captured from the enclosing code.
    lexical_this: bool,
    /// A function a transform made for an expression (see
    /// `ast::Module::narrowing_fns`): the narrowed property paths of the
    /// variables it captures are those of the enclosing code.
    inherits_fields: bool,
    captures: Vec<closure::CaptureInfo>,
    /// Names of locals that must be boxed (see `closure::boxed_names`).
    boxed_names: HashSet<String>,
    /// Names nested functions assign (see `closure::closure_assigned`).
    closure_assigned: HashSet<String>,
    /// The function's own name and type, for recursion.
    self_name: Option<(String, Option<Ty>)>,
    /// Whether the closure referred to itself by `self_name`.
    self_used: bool,
    /// Narrowed types of paths at the current point (see `narrow`).
    narrow: HashMap<narrow::NKey, Ty>,
    /// Counts the code checked so far that may run other code or write
    /// state (calls, assignments, `await`, `yield`, and entering loops and
    /// `try`); see `fresh`.
    effects: u64,
    /// For narrowed fields and module variables: the value of `effects`
    /// when the narrowing test was made. While it is unchanged, nothing can
    /// have changed the path, and narrowed reads need no check (design doc
    /// 11.14).
    fresh: HashMap<narrow::NKey, u64>,
    /// The scope `var` declarations go to (the function body's).
    var_scope: usize,
    /// Locals declared with `var` (a second declaration assigns).
    var_locals: HashSet<LocalId>,
    /// In a generator: the type of the values it yields.
    yield_ty: Option<Ty>,
    /// In a generator or async function: its hidden variables.
    resumable: Option<generator::Resumable>,
    /// In the first pass over the statements after an evolving array's
    /// declaration (see `evolve`).
    probing: bool,
    /// While probing: the evolving arrays, with the span of their
    /// initializer.
    evolving: Vec<(evolve::Slot, Span)>,
    /// While probing: the array types evolving arrays are first used as
    /// (passed where `T[]` is expected; see `note_evolving_use`).
    evolve_uses: Vec<(evolve::Slot, Ty)>,
    /// Element types learned by probes, by initializer span.
    evolved: HashMap<Span, Ty>,
    /// With an inferred return type: a `return` widened it (see
    /// `inferred_ret`).
    ret_widened: bool,
    /// With an inferred return type: a `return []` seen before any other
    /// return (typed by the later returns; see `check_return`).
    ret_empty_array: Option<Span>,
    /// Type predicates on `const` local arrow/function values.
    local_predicates: HashMap<LocalId, ResolvedPredicate>,
    /// Variables and functions declared before their declaration for a
    /// nested function in an earlier statement (see `forward_declare`), by
    /// declaration span.
    forward: HashMap<Span, LocalId>,
    /// Overload signatures of nested function declarations.
    local_overloads: HashMap<LocalId, Vec<overload::Overload>>,
    /// Compile-time constant values of `const` locals (for computed property
    /// keys).
    const_locals: HashMap<LocalId, hir::Const>,
    /// `const` locals initialized with an object literal: their statements'
    /// spans (see `literal_layouts`).
    literal_locals: HashMap<LocalId, Span>,
    /// `const` locals initialized with a condition (`const ok = x !== null
    /// && ...`): the condition, whose facts testing the local gives (as
    /// TypeScript's aliased conditions; see `cond_facts`).
    cond_aliases: HashMap<LocalId, ast::Expr>,
    /// The names the function's body assigns (`None`: not known), for
    /// aliased conditions on parameters (see `cond_facts`).
    assigned_names: Option<HashSet<String>>,
    /// A lambda's `void` return type from its context, not written: its
    /// `return`s may give values (discarded), as TypeScript allows
    /// (`(key) => { ...; return false; }` for `(key: string) => void`).
    void_from_context: bool,
    /// In a version of a function for a number of rest arguments: the rest
    /// parameter's name and that number (see `restspec`).
    rest_spec: Option<(String, usize)>,
}

impl FnCtx {
    fn new(ret: RetMode, is_init: bool, n_globals: usize) -> Self {
        Self {
            locals: Vec::new(),
            scopes: vec![HashMap::default()],
            ret,
            labels: Vec::new(),
            pending_labels: Vec::new(),
            dict_keys: Vec::new(),
            is_init,
            declared_globals: vec![false; n_globals],
            this_class: None,
            class_scope: None,
            in_ctor: false,
            ctor_body_depth: 0,
            pending_setup: None,
            is_lambda: false,
            lexical_this: false,
            inherits_fields: false,
            captures: Vec::new(),
            boxed_names: HashSet::default(),
            closure_assigned: HashSet::default(),
            self_name: None,
            self_used: false,
            narrow: HashMap::default(),
            effects: 0,
            fresh: HashMap::default(),
            var_scope: 0,
            var_locals: HashSet::default(),
            yield_ty: None,
            resumable: None,
            probing: false,
            evolving: Vec::new(),
            evolve_uses: Vec::new(),
            evolved: HashMap::default(),
            ret_widened: false,
            ret_empty_array: None,
            local_predicates: HashMap::default(),
            forward: HashMap::default(),
            local_overloads: HashMap::default(),
            const_locals: HashMap::default(),
            cond_aliases: HashMap::default(),
            assigned_names: None,
            void_from_context: false,
            literal_locals: HashMap::default(),
            rest_spec: None,
        }
    }

    fn add_local(&mut self, name: &str, ty: Ty) -> LocalId {
        self.locals.push(hir::Local {
            name: name.to_string(),
            ty,
            boxed: self.boxed_names.contains(name),
        });
        LocalId(self.locals.len() as u32 - 1)
    }
}

impl<'a> Checker<'a> {
    /// Adds a function the checker built (see [`SynthFunc`]).
    pub(crate) fn push_synth_func(&mut self, f: SynthFunc) -> FuncId {
        let id = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: f.name,
            source: FuncSource::Abstract,
            params: f.params,
            ret: f.ret,
            state: CheckState::Done,
            hir: f.hir,
            exported: false,
            this_class: f.this_class,
            class_scope: f.class_scope,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        id
    }

    fn new(module: &'a ast::Module, hosts: &[HostSig]) -> Self {
        Self {
            in_loop: false,
            keep_literals: false,
            alias_depth: 0,
            literal_ctx: false,
            module,
            hosts: hosts.to_vec(),
            diags: Diagnostics::new(),
            funcs: Vec::new(),
            classes: Vec::new(),
            class_ids: Default::default(),
            class_fields: Default::default(),
            iface_ids: Default::default(),
            ifaces: Vec::new(),
            aliases: HashMap::default(),
            resolving_aliases: Vec::new(),
            recursive_aliases: HashMap::default(),
            recursive_unions: HashMap::default(),
            anon_iface_ns: HashMap::default(),
            type_scope: Tracked::default(),
            type_lookup: std::cell::Cell::new(false),
            layout_hints: HashMap::default(),
            note_layouts: NoteLayouts::ByName,
            open_fit_assumed: Vec::new(),
            literal_spreads: HashMap::default(),
            found_layouts: Vec::new(),
            literal_globals: HashMap::default(),
            pattern_globals: HashMap::default(),
            missing_ok: false,
            index_missing_ok: false,
            ident_missing_ok: false,
            dict_missing_ok: false,
            keep_literal_unions: false,
            tuple_ret_hint: None,
            infer_literals: false,
            match_missing_ok: false,
            recursive_generic_unions: HashMap::default(),
            used_ifaces: Vec::new(),
            used_iface_ids: HashMap::default(),
            opened_ifaces: Vec::new(),
            sticky_opened: HashSet::default(),
            shape_classes: HashMap::default(),
            types: Vec::new(),
            type_descs: HashMap::default(),
            ctor_ifaces: HashMap::default(),
            class_typeofs: HashMap::default(),
            class_values: HashMap::default(),
            overloads: HashMap::default(),
            generic_overloads: HashMap::default(),
            predicates: HashMap::default(),
            global_predicates: HashMap::default(),
            rec_guess: HashSet::default(),
            spec_depth: 0,
            contextual_void: HashSet::default(),
            body_diags: Vec::new(),
            typeof_waits: None,
            typeof_later: false,
            late_sigs: Vec::new(),
            rest_specs: HashMap::default(),
            any_casts: HashMap::default(),
            rest_arity: HashMap::default(),
            rest_methods: Vec::new(),
            native_imports: Vec::new(),
            proto_methods: HashMap::default(),
            builtin_impls: Vec::new(),
            array_upcasts: Vec::new(),
            guess_dependents: Vec::new(),
            outer: Vec::new(),
            adapters: HashMap::default(),
            type_env: Vec::new(),
            call_expected: None,
            inst_sites: HashMap::default(),
            site: None,
            inst_depth: 0,
            func_inst_depth: HashMap::default(),
            class_inst_depth: HashMap::default(),
            resolving_generic_aliases: Vec::new(),
            typeof_locals: HashMap::default(),
            typeof_pending: HashSet::default(),
            on_demand_types: HashMap::default(),
            fn_instances: HashMap::default(),
            default_fillers: HashMap::default(),
            maybe_fillers: HashMap::default(),
            temps: 0,
            accessor_names: HashSet::default(),
            field_accessor_thunks: HashMap::default(),
            length_thunks: HashMap::default(),
            fewer_params_thunks: HashMap::default(),
            override_thunks: Vec::new(),
            opt_method_thunks: HashMap::default(),
            class_member_names: HashMap::default(),
            field_fits: None,
            quiet_mismatch: false,
            fn_field_trials: Vec::new(),
            enums: Vec::new(),
            ns: String::new(),
            local_types: Vec::new(),
            class_captures: HashMap::default(),
            discriminants: HashMap::default(),
            const_globals: HashMap::default(),
            mapped_keys: Vec::new(),
            ts_imports: Vec::new(),
            ts_exports: Vec::new(),
            linked_imports: HashSet::default(),
            host_namespaces: Vec::new(),
            module_exports: Tracked::default(),
            imported_locals: HashSet::default(),
            failed_imports: HashSet::default(),
            error_args: 0,
            bound_methods: HashMap::default(),
            method_instances: HashMap::default(),
            class_instances: HashMap::default(),
            iface_instances: HashMap::default(),
            alias_instances: HashMap::default(),
            globals: Vec::new(),
            let_globals: HashMap::default(),
            var_globals: HashSet::default(),
            module_scope: Tracked::default(),
            prelude_names: HashSet::default(),
            prelude_ifaces: HashSet::default(),
            global_file_ifaces: HashSet::default(),
            no_implicit_open: false,
            absent_ok: false,
            by_name_stack: Vec::new(),
            ns_merges: Vec::new(),
            init: None,
            next_label: 0,
        }
    }

    fn error(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.diags
            .push(Diagnostic::error(code, msg).with_span(span));
    }

    fn new_label(&mut self) -> LabelId {
        self.next_label += 1;
        LabelId(self.next_label - 1)
    }

    /// Resolves a type annotation.
    fn resolve_type(&mut self, t: &ast::TypeExpr) -> Ty {
        let id = match t {
            ast::TypeExpr::Named(id) => {
                if let Some(t) = self.type_param(&id.name) {
                    return t;
                }
                id
            }
            ast::TypeExpr::Array(elem, _) => return self.array_type(elem),
            ast::TypeExpr::Generic { name, args, .. }
                if name.name == ast::DEFINITE_TYPE && args.len() == 1 =>
            {
                return self.resolve_type(&args[0]);
            }
            ast::TypeExpr::ReadonlyArray(elem, _) => {
                return match self.array_type(elem).elem() {
                    Some(e) => Ty::readonly_array(e),
                    None => Ty::Error,
                };
            }
            ast::TypeExpr::Object(members, span) => return self.object_type(members, *span),
            ast::TypeExpr::Intersection(members, span) => {
                let tys: Vec<Ty> = members.iter().map(|m| self.resolve_type(m)).collect();
                return self.intersection_type(tys, *span);
            }
            ast::TypeExpr::Union(members, span) => {
                let tys: Vec<Ty> = members.iter().map(|m| self.resolve_type(m)).collect();
                // As in tsc, `never` adds nothing to a union, and `void` in
                // one (`void | Promise<void>`) is `undefined`.
                let tys: Vec<Ty> = tys
                    .into_iter()
                    .filter(|t| *t != Ty::Never)
                    .map(|t| if t == Ty::Void { Ty::Undefined } else { t })
                    .collect();
                if tys.is_empty() {
                    return Ty::Never;
                }
                if tys.len() == 1 {
                    return tys[0];
                }
                if tys.iter().any(|t| !t.is_value()) {
                    self.error(
                        codes::TYPE_MISMATCH,
                        "a union cannot contain `void` or `never`",
                        *span,
                    );
                    return Ty::Error;
                }
                return Ty::union(tys);
            }
            ast::TypeExpr::Func {
                type_params,
                params,
                ret,
                rest,
                ..
            } => {
                if !type_params.is_empty() {
                    let mut env = Vec::with_capacity(type_params.len());
                    for tp in type_params {
                        let bound = tp
                            .default
                            .as_ref()
                            .or(tp.constraint.as_ref())
                            .map(|t| self.with_type_env(&env, |this| this.resolve_type(t)))
                            .unwrap_or(Ty::Unknown);
                        env.push((tp.name.name.clone(), bound));
                    }
                    return self.with_type_env(&env, |this| {
                        let ps = params.iter().map(|p| this.resolve_type(p)).collect();
                        let r = this.resolve_type(ret);
                        Ty::func_rest(ps, r, *rest)
                    });
                }
                let ps = params.iter().map(|p| self.resolve_type(p)).collect();
                let r = self.resolve_type(ret);
                return Ty::func_rest(ps, r, *rest);
            }
            ast::TypeExpr::Ctor {
                params,
                ret,
                rest,
                is_abstract,
                ..
            } => {
                let ps = params.iter().map(|p| self.resolve_type(p)).collect();
                let r = self.resolve_type(ret);
                return self.ctor_type(ps, r, *rest, *is_abstract);
            }
            ast::TypeExpr::Internal(raw, _) => return Ty::from_raw(*raw),
            ast::TypeExpr::Predicate(p) => {
                // Validate the predicate target type if present.
                if let Some(ty) = &p.ty {
                    let _ = self.resolve_type(ty);
                }
                return if p.asserts { Ty::Void } else { Ty::Bool };
            }
            ast::TypeExpr::Infer { name, span, .. } => {
                if let Some(t) = self.type_param(&name.name) {
                    return t;
                }
                self.error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "`infer {}` can only appear inside the `extends` clause of a conditional type",
                        name.name
                    ),
                    *span,
                );
                return Ty::Error;
            }
            ast::TypeExpr::Literal(..)
            | ast::TypeExpr::Tuple(..)
            | ast::TypeExpr::KeyOf(..)
            | ast::TypeExpr::TypeOf(_)
            | ast::TypeExpr::TypeOfGeneric { .. }
            | ast::TypeExpr::Index { .. }
            | ast::TypeExpr::Conditional { .. }
            | ast::TypeExpr::Mapped { .. }
            | ast::TypeExpr::TemplateLiteral { .. } => return self.resolve_type_op(t),
            ast::TypeExpr::Generic { name, args, span } => {
                if self.is_builtin_type(name, "Array") && args.len() == 1 {
                    return self.array_type(&args[0]);
                }
                if let Some(t) = self.builtin_generic(name, args) {
                    return t;
                }
                return self.resolve_generic(name, args, *span);
            }
        };
        // (The integer types and `f32` / `f64` are the prelude's and the
        // extensions' only: user code has only `number`, design doc 1.3.)
        let internal = matches!(id.name.as_str(), "f64" | "f32" | "i32" | "i64" | "u8")
            && self.in_prelude(id.span);
        match id.name.as_str() {
            "number" => Ty::F64,
            "f64" if internal => Ty::F64,
            "f32" if internal => Ty::F32,
            "i32" if internal => Ty::I32,
            "i64" if internal => Ty::I64,
            "u8" if internal => Ty::U8,
            "boolean" => Ty::Bool,
            "string" => Ty::Str,
            "void" => Ty::Void,
            "never" => Ty::Never,
            "null" => Ty::Null,
            "undefined" => Ty::Undefined,
            "any" => Ty::Any,
            "unknown" => Ty::Unknown,
            "object" => Ty::AnyObject,
            "symbol" => match self.prelude_get("__symbol").as_ref() {
                Some(Binding::Class(c)) => self.classes[*c].ty,
                _ => {
                    self.error(codes::UNKNOWN_TYPE, "`symbol` is not available", id.span);
                    Ty::Error
                }
            },
            // `bigint` is the prelude's class `__bigint` (see
            // `prelude/bigint.ts`).
            "bigint" => match self.prelude_get("__bigint").as_ref() {
                Some(Binding::Class(c)) => self.classes[*c].ty,
                _ => {
                    self.error(codes::UNKNOWN_TYPE, "`bigint` is not available", id.span);
                    Ty::Error
                }
            },
            other
                if matches!(
                    self.type_get(other),
                    Some(
                        Binding::Class(_)
                            | Binding::Interface(_)
                            | Binding::Alias(_)
                            | Binding::HostClass(_)
                            | Binding::Enum(_)
                    )
                ) =>
            {
                match self.type_get(other) {
                    Some(Binding::HostClass(h)) => self.hosts[h.0 as usize].ret,
                    Some(Binding::Class(c)) if !self.classes[c].type_params.is_empty() => {
                        if all_defaulted(&self.classes[c].type_params) {
                            self.resolve_generic(id, &[], id.span)
                        } else {
                            self.needs_type_args(id)
                        }
                    }
                    Some(Binding::Interface(i)) if !self.ifaces[i].type_params.is_empty() => {
                        if all_defaulted(&self.ifaces[i].type_params) {
                            self.resolve_generic(id, &[], id.span)
                        } else {
                            self.needs_type_args(id)
                        }
                    }
                    Some(Binding::Class(c)) => self.classes[c].ty,
                    Some(Binding::Interface(i)) => self.ifaces[i].ty,
                    Some(Binding::Alias(item)) => self.resolve_alias(id, item),
                    Some(Binding::Enum(e)) => self.enums[e].ty,
                    _ => unreachable!(),
                }
            }
            // Regular expression matches (C6b): arrays of
            // `string | undefined` with `index` / `input` / `groups`.
            "RegExpMatchArray" => Ty::match_array(false),
            "RegExpExecArray" => Ty::match_array(true),
            "RegExpIndicesArray" => {
                let pair = crate::typeops::tuple_type(vec![Ty::F64, Ty::F64]);
                Ty::match_indices(Ty::union([pair, Ty::Undefined]))
            }
            other
                if self
                    .failed_imports
                    .contains(&(id.span.file, other.to_string())) =>
            {
                Ty::Error
            }
            other => {
                self.error(
                    codes::UNKNOWN_TYPE,
                    format!("cannot find type `{other}`"),
                    id.span,
                );
                Ty::Error
            }
        }
    }

    fn array_type(&mut self, elem: &ast::TypeExpr) -> Ty {
        let e = self.resolve_type(elem);
        // `never[]` is the empty array (and the empty tuple).
        if !e.is_value() && e != Ty::Never {
            self.error(
                codes::TYPE_MISMATCH,
                format!("arrays cannot hold `{e}` values"),
                elem.span(),
            );
            return Ty::Error;
        }
        if e == Ty::Error {
            return Ty::Error;
        }
        Ty::array(e)
    }

    /// Declares hosts, functions and module-level variables.
    fn collect(&mut self) {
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
                    let ns = module
                        .stmt_ns
                        .iter()
                        .find(|(k, _)| *k == index)
                        .map(|(_, n)| n.clone())
                        .unwrap_or_default();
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
                name, type_params, ..
            } = item
            {
                if type_params.is_empty() {
                    self.resolve_alias(name, index);
                }
            }
        }
    }

    /// The type of a parameter with a type annotation (`T | null` for an
    /// optional parameter `x?: T`).
    fn param_type_of(&mut self, p: &ast::Param, t: &ast::TypeExpr) -> Ty {
        let ty = self.resolve_type(t);
        if p.optional && ty != Ty::Error {
            Ty::union([ty, Ty::Undefined])
        } else {
            ty
        }
    }

    fn implicit_any(&mut self, p: &ast::Param) {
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

    /// The `HostKind::Class` entry of a host class type.
    pub(crate) fn host_class_of(&self, ty: Ty) -> Option<u32> {
        if !matches!(ty.kind_ref(), hir::TyKind::Class(_)) {
            return None;
        }
        self.hosts
            .iter()
            .position(|h| h.kind == hir::HostKind::Class && h.ret == ty)
            .map(|i| i as u32)
    }

    /// The host entry of a constructor or method of host class `class`.
    pub(crate) fn host_member(&self, class: u32, name: Option<&str>) -> Option<HostFnId> {
        self.hosts
            .iter()
            .position(|h| match (h.kind, name) {
                (hir::HostKind::Constructor(c), None) => c == class,
                (hir::HostKind::Method(c), Some(n)) => c == class && h.name == n,
                _ => false,
            })
            .map(|i| HostFnId(i as u32))
    }

    /// Binds the names imported from a host module.
    /// Pre-populates `accessor_names` with every property name that has a
    /// getter/setter (in any class, local class, or object literal) or is an
    /// optional method in any interface/object type, so interfaces can emit
    /// accessor-backed `get#`/`set#` dispatch before any interface is resolved.
    fn pre_scan_accessors(&mut self, module: &ast::Module) {
        fn scan_type(te: &ast::TypeExpr, names: &mut HashSet<String>) {
            match te {
                ast::TypeExpr::Object(sigs, _) => scan_sigs(sigs, names),
                ast::TypeExpr::Array(e, _)
                | ast::TypeExpr::ReadonlyArray(e, _)
                | ast::TypeExpr::KeyOf(e, _) => scan_type(e, names),
                ast::TypeExpr::Generic { args, .. }
                | ast::TypeExpr::Union(args, _)
                | ast::TypeExpr::Intersection(args, _)
                | ast::TypeExpr::TemplateLiteral { types: args, .. } => {
                    for a in args {
                        scan_type(a, names);
                    }
                }
                ast::TypeExpr::Tuple(elems, _) => {
                    for e in elems {
                        scan_type(e.ty(), names);
                    }
                }
                ast::TypeExpr::Func { params, ret, .. }
                | ast::TypeExpr::Ctor { params, ret, .. } => {
                    for p in params {
                        scan_type(p, names);
                    }
                    scan_type(ret, names);
                }
                ast::TypeExpr::Index { object, index, .. } => {
                    scan_type(object, names);
                    scan_type(index, names);
                }
                ast::TypeExpr::Conditional {
                    check,
                    extends,
                    then,
                    else_,
                    ..
                } => {
                    scan_type(check, names);
                    scan_type(extends, names);
                    scan_type(then, names);
                    scan_type(else_, names);
                }
                ast::TypeExpr::Mapped {
                    keys,
                    as_name,
                    value,
                    ..
                } => {
                    scan_type(keys, names);
                    if let Some(a) = as_name {
                        scan_type(a, names);
                    }
                    scan_type(value, names);
                }
                ast::TypeExpr::Infer { constraint, .. } => {
                    if let Some(c) = constraint {
                        scan_type(c, names);
                    }
                }
                ast::TypeExpr::Predicate(p) => {
                    if let Some(t) = &p.ty {
                        scan_type(t, names);
                    }
                }
                ast::TypeExpr::Named(_)
                | ast::TypeExpr::Literal(..)
                | ast::TypeExpr::TypeOf(_)
                | ast::TypeExpr::TypeOfGeneric { .. }
                | ast::TypeExpr::Internal(..) => {}
            }
        }
        fn scan_sigs(sigs: &[ast::MemberSig], names: &mut HashSet<String>) {
            for sig in sigs {
                match sig {
                    ast::MemberSig::Property {
                        name, ty, optional, ..
                    } => {
                        if *optional && matches!(ty, ast::TypeExpr::Func { .. }) {
                            names.insert(name.name.clone());
                        }
                        scan_type(ty, names);
                    }
                    ast::MemberSig::Method { params, ret, .. }
                    | ast::MemberSig::Ctor { params, ret, .. } => {
                        for p in params {
                            if let Some(t) = &p.ty {
                                scan_type(t, names);
                            }
                        }
                        scan_type(ret, names);
                    }
                }
            }
        }
        fn scan_expr(e: &ast::Expr, names: &mut HashSet<String>) {
            use ast::ExprKind as E;
            match &e.kind {
                E::Object(props) => {
                    for (k, v) in props {
                        if let Some(p) = k
                            .name
                            .strip_prefix("get#")
                            .or_else(|| k.name.strip_prefix("set#"))
                        {
                            names.insert(p.to_string());
                        }
                        scan_expr(v, names);
                    }
                }
                E::ObjectComputed(entries) => {
                    for entry in entries {
                        match entry {
                            ast::ObjEntry::Named(k, v) => {
                                if let Some(p) = k
                                    .name
                                    .strip_prefix("get#")
                                    .or_else(|| k.name.strip_prefix("set#"))
                                {
                                    names.insert(p.to_string());
                                }
                                scan_expr(v, names);
                            }
                            ast::ObjEntry::Computed(k, v) => {
                                scan_expr(k, names);
                                scan_expr(v, names);
                            }
                            ast::ObjEntry::Spread(v) => scan_expr(v, names),
                        }
                    }
                }
                E::Mapped { source, value, .. } => {
                    scan_expr(source, names);
                    scan_expr(value, names);
                }
                E::Array(xs) | E::Comma(xs) | E::Template { exprs: xs, .. } => {
                    xs.iter().for_each(|x| scan_expr(x, names));
                }
                E::Lambda(l) => match &l.body {
                    ast::LambdaBody::Expr(x) => scan_expr(x, names),
                    ast::LambdaBody::Block(b) => scan_stmts(&b.stmts, names),
                },
                E::Unary { expr: x, .. }
                | E::NonNull(x)
                | E::Chain(x)
                | E::Spread(x)
                | E::Await(x)
                | E::ConstAssert(x)
                | E::Jsx(x, _)
                | E::Instantiation { expr: x, .. }
                | E::InstanceOf { expr: x, .. }
                | E::Member { object: x, .. } => scan_expr(x, names),
                // (Compiled when parsed, see `tsl_syntax::jsx`.)
                E::JsxElement(_) => {}
                E::As { expr: x, ty } | E::Satisfies { expr: x, ty } => {
                    scan_expr(x, names);
                    scan_type(ty, names);
                }
                E::Yield { arg, .. } => {
                    if let Some(x) = arg {
                        scan_expr(x, names);
                    }
                }
                E::Binary { lhs, rhs, .. }
                | E::Logical { lhs, rhs, .. }
                | E::Assign {
                    target: lhs,
                    value: rhs,
                    ..
                }
                | E::Index {
                    object: lhs,
                    index: rhs,
                    ..
                }
                | E::InstanceOfExpr { expr: lhs, rhs } => {
                    scan_expr(lhs, names);
                    scan_expr(rhs, names);
                }
                E::Update { target, .. } => scan_expr(target, names),
                E::Call { callee, args, .. } | E::NewExpr { callee, args, .. } => {
                    scan_expr(callee, names);
                    args.iter().for_each(|x| scan_expr(x, names));
                }
                E::New { args, .. } => args.iter().for_each(|x| scan_expr(x, names)),
                E::Cond { cond, then, else_ } => {
                    scan_expr(cond, names);
                    scan_expr(then, names);
                    scan_expr(else_, names);
                }
                E::AssignPattern { value, .. } => scan_expr(value, names),
                E::Number { .. }
                | E::Bool(_)
                | E::Str(_)
                | E::BigInt(_)
                | E::Ident(_)
                | E::This
                | E::Super
                | E::Null
                | E::ClassExpr { .. } => {}
            }
        }
        fn scan_class(c: &ast::ClassDecl, names: &mut HashSet<String>) {
            for m in &c.methods {
                if let Some(p) = m
                    .name
                    .name
                    .strip_prefix("get#")
                    .or_else(|| m.name.name.strip_prefix("set#"))
                {
                    names.insert(p.to_string());
                }
                if let Some(b) = &m.body {
                    scan_stmts(&b.stmts, names);
                }
            }
            for f in &c.fields {
                if let Some(e) = &f.init {
                    scan_expr(e, names);
                }
            }
            if let Some(ct) = &c.ctor {
                scan_stmts(&ct.body.stmts, names);
            }
            for (_, b) in &c.static_blocks {
                scan_stmts(&b.stmts, names);
            }
        }
        fn scan_stmts(stmts: &[ast::Stmt], names: &mut HashSet<String>) {
            use ast::StmtKind as S;
            for s in stmts {
                match &s.kind {
                    S::Let { ty, init, .. } => {
                        if let Some(t) = ty {
                            scan_type(t, names);
                        }
                        if let Some(e) = init {
                            scan_expr(e, names);
                        }
                    }
                    S::LetPattern { ty, init, .. } | S::Using { ty, init, .. } => {
                        if let Some(t) = ty {
                            scan_type(t, names);
                        }
                        scan_expr(init, names);
                    }
                    S::Expr(e) | S::Throw(e) => scan_expr(e, names),
                    S::Return(Some(e)) => scan_expr(e, names),
                    S::Return(None) | S::Break(_) | S::Continue(_) | S::Empty => {}
                    S::Block(b) => scan_stmts(&b.stmts, names),
                    S::If { cond, then, else_ } => {
                        scan_expr(cond, names);
                        scan_stmts(std::slice::from_ref(then), names);
                        if let Some(el) = else_ {
                            scan_stmts(std::slice::from_ref(el), names);
                        }
                    }
                    S::While { cond, body } | S::DoWhile { body, cond } => {
                        scan_expr(cond, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::For {
                        init,
                        cond,
                        update,
                        body,
                    } => {
                        if let Some(i) = init {
                            scan_stmts(std::slice::from_ref(i), names);
                        }
                        if let Some(c) = cond {
                            scan_expr(c, names);
                        }
                        if let Some(u) = update {
                            scan_expr(u, names);
                        }
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::ForOf { iterable, body, .. } => {
                        scan_expr(iterable, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::ForIn { object, body, .. } => {
                        scan_expr(object, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::Switch { disc, cases } => {
                        scan_expr(disc, names);
                        for c in cases {
                            if let Some(t) = &c.test {
                                scan_expr(t, names);
                            }
                            scan_stmts(&c.body, names);
                        }
                    }
                    S::Try {
                        body,
                        catch,
                        finally,
                    } => {
                        scan_stmts(&body.stmts, names);
                        if let Some(c) = catch {
                            scan_stmts(&c.body.stmts, names);
                        }
                        if let Some(f) = finally {
                            scan_stmts(&f.stmts, names);
                        }
                    }
                    S::Labeled { body, .. } => scan_stmts(std::slice::from_ref(body), names),
                    S::Function(f) => scan_stmts(&f.body.stmts, names),
                    S::LocalClass { .. } | S::LocalGenericFn { .. } | S::LocalType { .. } => {}
                }
            }
        }
        let mut names = HashSet::default();
        for item in &module.items {
            match item {
                ast::Item::Class(c) => scan_class(c, &mut names),
                ast::Item::Interface(d) => scan_sigs(&d.members, &mut names),
                ast::Item::TypeAlias { ty, .. } => scan_type(ty, &mut names),
                ast::Item::Function(f) => {
                    for p in &f.params {
                        if let Some(t) = &p.ty {
                            scan_type(t, &mut names);
                        }
                    }
                    if let Some(t) = &f.ret {
                        scan_type(t, &mut names);
                    }
                    scan_stmts(&f.body.stmts, &mut names);
                }
                ast::Item::Stmt(s) => scan_stmts(std::slice::from_ref(s), &mut names),
                _ => {}
            }
        }
        self.accessor_names.extend(names);
    }

    fn declare_import(&mut self, d: &ast::ImportDecl) {
        if d.module_ns.is_some() {
            self.ts_imports.push(d.clone());
            return;
        }
        if d.source.starts_with("./") || d.source.starts_with("../") {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{}`", d.source),
                d.source_span,
            );
            return;
        }
        let in_module = |h: &HostSig| {
            h.module.as_deref() == Some(d.source.as_str())
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        };
        let Some(first_host) = self.hosts.iter().find(|h| in_module(h)) else {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{}`", d.source),
                d.source_span,
            );
            self.fail_imports(d);
            return;
        };
        // The prelude imports like an extension's wrapper module, as the
        // importer `<prelude>`; the names it imports are visible to prelude
        // code only. (Extension wrapper modules count as prelude files for
        // diagnostics but have their own namespace.)
        let from_prelude = d.ns.is_empty() && self.in_prelude(d.source_span);
        if let Some(allowed) = &first_host.allowed_importers {
            let importer = from_prelude.then_some(PRELUDE_IMPORTER).or_else(|| {
                self.module
                    .virtual_modules
                    .iter()
                    .find(|(ns, _)| ns == &d.ns)
                    .map(|(_, name)| name.as_str())
            });
            if !importer.is_some_and(|m| allowed.iter().any(|a| a == m)) {
                self.error(
                    codes::PRIVATE_MODULE,
                    format!(
                        "module `{}` is private and can only be imported by its owning extension",
                        d.source
                    ),
                    d.source_span,
                );
                return;
            }
        }
        let ns = if from_prelude {
            namespace::PRELUDE_NS
        } else {
            d.ns.as_str()
        };
        let qualify = |local: &ast::Ident| ast::Ident {
            name: if ns.is_empty() {
                local.name.clone()
            } else {
                format!("{ns}.{}", local.name)
            },
            span: local.span,
        };
        if let Some(ns_local) = &d.namespace {
            let idx = self.host_ns_id(&d.source);
            let q = qualify(ns_local);
            self.imported_locals.insert(q.name.clone());
            self.declare_module_name(&q, Binding::HostNamespace(idx));
        }
        if let Some(def_local) = &d.default {
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == "default");
            let binding = match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    }
                }
                None => Binding::HostNamespace(self.host_ns_id(&d.source)),
            };
            let q = qualify(def_local);
            self.imported_locals.insert(q.name.clone());
            self.declare_module_name(&q, binding);
        }
        for n in &d.names {
            // A function whose types the prelude declares.
            let declared = self.module.items.iter().position(|it| {
                matches!(it, ast::Item::Function(f) if f.native.as_ref().is_some_and(|(m, x)| {
                    *m == d.source && *x == n.imported.name
                }))
            });
            if let Some(item) = declared.filter(|_| from_prelude) {
                let q = qualify(&n.local);
                self.imported_locals.insert(q.name.clone());
                self.native_imports.push((q, item));
                continue;
            }
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == n.imported.name);
            match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    let binding = if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    };
                    let q = qualify(&n.local);
                    self.imported_locals.insert(q.name.clone());
                    self.declare_module_name(&q, binding)
                }
                None => {
                    self.error(
                        codes::NO_EXPORT,
                        format!(
                            "module `{}` has no export named `{}`",
                            d.source, n.imported.name
                        ),
                        n.imported.span,
                    );
                    let q = qualify(&n.local);
                    self.fail_import(&q);
                }
            }
        }
    }

    /// Binds the names of import `d`, whose module was not found, as
    /// failed (see `fail_import`).
    fn fail_imports(&mut self, d: &ast::ImportDecl) {
        let qualify = |local: &ast::Ident| ast::Ident {
            name: if d.ns.is_empty() {
                local.name.clone()
            } else {
                format!("{}.{}", d.ns, local.name)
            },
            span: local.span,
        };
        let locals: Vec<ast::Ident> = d
            .namespace
            .iter()
            .chain(d.default.iter())
            .chain(d.names.iter().map(|n| &n.local))
            .map(qualify)
            .collect();
        for q in locals {
            self.fail_import(&q);
        }
    }

    /// A name whose import failed (and was reported): a constant of the
    /// error type, and the error type as a type, so that its uses report
    /// nothing more (TypeScript types it `any`).
    fn fail_import(&mut self, q: &ast::Ident) {
        let bare = q.name.rsplit('.').next().unwrap_or(&q.name).to_string();
        if !self.failed_imports.insert((q.span.file, bare)) {
            return;
        }
        if self.module_scope.contains_key(&q.name) {
            return;
        }
        let id = GlobalId(self.globals.len() as u32);
        self.globals.push(GlobalInfo {
            name: q.name.clone(),
            ty: Some(Ty::Error),
            span: q.span,
            maybe_unset: false,
        });
        self.imported_locals.insert(q.name.clone());
        self.declare_module_name(q, Binding::Global { id, mutable: false });
    }

    fn host_ns_id(&mut self, module: &str) -> usize {
        if let Some(i) = self.host_namespaces.iter().position(|m| m == module) {
            return i;
        }
        self.host_namespaces.push(module.to_string());
        self.host_namespaces.len() - 1
    }

    pub(crate) fn host_member_in(&self, module: &str, name: &str) -> Option<Binding> {
        let i = self.hosts.iter().position(|h| {
            h.module.as_deref() == Some(module)
                && h.name == name
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        })?;
        let id = HostFnId(i as u32);
        Some(if self.hosts[i].kind == hir::HostKind::Class {
            Binding::HostClass(id)
        } else {
            Binding::Host(id)
        })
    }

    fn declare_export(&mut self, d: &ast::ExportDecl) {
        if d.source.is_none() || d.module_ns.is_some() {
            self.ts_exports.push(d.clone());
            return;
        }
        let src = d.source.as_deref().unwrap_or("");
        if src.starts_with("./") || src.starts_with("../") {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{src}`"),
                d.source_span,
            );
            return;
        }
        let in_module = |h: &HostSig| {
            h.module.as_deref() == Some(src)
                && matches!(
                    h.kind,
                    hir::HostKind::Function | hir::HostKind::AsyncFunction | hir::HostKind::Class
                )
        };
        let Some(first_host) = self.hosts.iter().find(|h| in_module(h)) else {
            self.error(
                codes::UNKNOWN_MODULE,
                format!("cannot find module `{src}`"),
                d.source_span,
            );
            return;
        };
        if let Some(allowed) = &first_host.allowed_importers {
            let importer = self
                .module
                .virtual_modules
                .iter()
                .find(|(ns, _)| ns == &d.ns)
                .map(|(_, name)| name.as_str());
            if !importer.is_some_and(|m| allowed.iter().any(|a| a == m)) {
                self.error(
                    codes::PRIVATE_MODULE,
                    format!(
                        "module `{src}` is private and can only be imported by its owning extension"
                    ),
                    d.source_span,
                );
                return;
            }
        }
        if let Some(alias) = &d.all {
            if let Some(a) = alias {
                let idx = self.host_ns_id(src);
                self.module_exports
                    .entry((d.ns.clone(), a.name.clone()))
                    .or_insert(Binding::HostNamespace(idx));
                return;
            }
            for (i, h) in self.hosts.iter().enumerate() {
                if !in_module(h) {
                    continue;
                }
                let id = HostFnId(i as u32);
                let binding = if h.kind == hir::HostKind::Class {
                    Binding::HostClass(id)
                } else {
                    Binding::Host(id)
                };
                self.module_exports
                    .entry((d.ns.clone(), h.name.clone()))
                    .or_insert(binding);
            }
            return;
        }
        for n in &d.names {
            let found = self
                .hosts
                .iter()
                .position(|h| in_module(h) && h.name == n.local.name);
            match found {
                Some(i) => {
                    let id = HostFnId(i as u32);
                    let binding = if self.hosts[i].kind == hir::HostKind::Class {
                        Binding::HostClass(id)
                    } else {
                        Binding::Host(id)
                    };
                    self.module_exports
                        .insert((d.ns.clone(), n.exported.name.clone()), binding);
                }
                None => self.error(
                    codes::NO_EXPORT,
                    format!("module `{src}` has no export named `{}`", n.local.name),
                    n.local.span,
                ),
            }
        }
    }

    /// Looks up export `name` from module namespace `target`.
    pub(crate) fn resolve_export(&self, target: &str, name: &str) -> Option<Binding> {
        if self.type_lookup.get() {
            let key = if target.is_empty() {
                name.to_string()
            } else {
                format!("{target}.{name}")
            };
            if let Some(&b) = self.type_scope.get(&key) {
                return Some(b);
            }
        }
        if let Some(&b) = self
            .module_exports
            .get(&(target.to_string(), name.to_string()))
        {
            return Some(b);
        }
        if name == "default" {
            let local = self
                .module
                .default_exports
                .iter()
                .find(|(ns, _)| ns == target)
                .map(|(_, n)| n.as_str())?;
            return if target.is_empty() {
                self.module_scope.get(local).copied()
            } else {
                self.module_scope.get(&format!("{target}.{local}")).copied()
            };
        }
        let q = if target.is_empty() {
            name.to_string()
        } else {
            format!("{target}.{name}")
        };
        if self.imported_locals.contains(&q) {
            return None;
        }
        if let Some(&b) = self.module_scope.get(&q) {
            return Some(b);
        }
        // A member of the namespace merged with the `export =` value
        // (`namespace path { interface ParsedPath ... }`, `export = path`).
        let local = self
            .module
            .default_exports
            .iter()
            .find(|(ns, _)| ns == target)
            .map(|(_, n)| n.clone())?;
        let dq = if target.is_empty() {
            local
        } else {
            format!("{target}.{local}")
        };
        let i = self.module_scope.get(&dq).and_then(|&b| match b {
            Binding::Namespace(i) => Some(i),
            b => self.merged_ns(b),
        })?;
        let ns = self.module.namespaces[i].clone();
        if ns == target {
            return None;
        }
        self.resolve_export(&ns, name)
    }

    /// Links module exports, re-exports, and imports to a fixpoint (first
    /// for types, then for functions and variables); `last` reports missing
    /// names.
    pub(crate) fn link_modules(&mut self, last: bool) {
        // (Asked for on demand, many times: nothing to link when no name
        // was declared since.)
        let changed =
            self.module_scope.changed || self.module_exports.changed || self.type_scope.changed;
        let mut progress = changed;
        while progress {
            progress = self.link_exports_pass(false);
            progress |= self.link_imports_pass(false);
        }
        self.module_scope.changed = false;
        self.module_exports.changed = false;
        self.type_scope.changed = false;
        if last {
            self.link_exports_pass(true);
            self.link_imports_pass(true);
        }
    }

    fn link_exports_pass(&mut self, report: bool) -> bool {
        let mut progress = false;
        let module = self.module;
        for d in self.ts_exports.clone() {
            match (&d.source, &d.all) {
                // Local `export { a, b as c, d as default }`.
                (None, None) => {
                    for n in &d.names {
                        let key = (d.ns.clone(), n.exported.name.clone());
                        let q = if d.ns.is_empty() {
                            n.local.name.clone()
                        } else {
                            format!("{}.{}", d.ns, n.local.name)
                        };
                        if self.module_exports.contains_key(&key) {
                            let now = self.module_scope.get(&q).copied();
                            progress |= self.upgrade_export(&key, now);
                            continue;
                        }
                        match self.module_scope.get(&q).copied() {
                            Some(b) => {
                                self.module_exports.insert(key, b);
                                progress = true;
                            }
                            None if report => self.error(
                                codes::UNRESOLVED_NAME,
                                format!("cannot find `{}` to export", n.local.name),
                                n.local.span,
                            ),
                            None => {}
                        }
                    }
                }
                // `export * as ns from "./mod"`.
                (Some(_), Some(Some(alias))) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    let key = (d.ns.clone(), alias.name.clone());
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        self.module_exports.entry(key)
                    {
                        let i = module
                            .namespaces
                            .iter()
                            .position(|n| *n == target)
                            .expect("module namespace");
                        e.insert(Binding::Namespace(i));
                        progress = true;
                    }
                }
                // `export * from "./mod"` (all named exports except `default`).
                (Some(_), Some(None)) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    let prefix = format!("{target}.");
                    let mut entries: Vec<(String, Binding)> = self
                        .module_exports
                        .iter()
                        .filter(|((ns, name), _)| ns == &target && name != "default")
                        .map(|((_, name), &b)| (name.clone(), b))
                        .collect();
                    for (q, &b) in self.module_scope.iter() {
                        if let Some(rest) = q.strip_prefix(&prefix) {
                            if !rest.contains('.')
                                && !rest.starts_with('#')
                                && !self.imported_locals.contains(q)
                            {
                                entries.push((rest.to_string(), b));
                            }
                        }
                    }
                    for (name, b) in entries {
                        let own_q = if d.ns.is_empty() {
                            name.clone()
                        } else {
                            format!("{}.{name}", d.ns)
                        };
                        if self.module_scope.contains_key(&own_q)
                            && !self.imported_locals.contains(&own_q)
                        {
                            continue;
                        }
                        let key = (d.ns.clone(), name);
                        if self.module_exports.contains_key(&key) {
                            // (A type the module has since declared a value
                            // of that name for: the value, with the type.)
                            progress |= self.upgrade_export(&key, Some(b));
                            continue;
                        }
                        self.module_exports.insert(key, b);
                        progress = true;
                    }
                }
                // `export { a, b as c, default as d } from "./mod"`.
                (Some(src), None) => {
                    let target = d.module_ns.clone().expect("TS re-export");
                    for n in &d.names {
                        let key = (d.ns.clone(), n.exported.name.clone());
                        if self.module_exports.contains_key(&key) {
                            let now = self.resolve_export(&target, &n.local.name);
                            progress |= self.upgrade_export(&key, now);
                            continue;
                        }
                        match self.resolve_export(&target, &n.local.name) {
                            Some(b) => {
                                self.module_exports.insert(key, b);
                                progress = true;
                            }
                            None if report => self.error(
                                codes::NO_EXPORT,
                                format!("module `{src}` has no export named `{}`", n.local.name),
                                n.local.span,
                            ),
                            None => {}
                        }
                    }
                }
                (None, Some(_)) => unreachable!("export * always has a source"),
            }
        }
        progress
    }

    /// The file declaring a module variable, function or class.
    fn binding_file(&self, b: Binding) -> Option<tsl_diagnostics::FileId> {
        let module = self.module;
        let item_file = |item: usize| {
            module
                .items
                .get(item)
                .and_then(namespace::item_name_span_pub)
                .map(|s| s.file)
        };
        match b {
            Binding::Global { id, .. } => Some(self.globals[id.0 as usize].span.file),
            Binding::Func(f) => match self.funcs[f.0 as usize].source {
                FuncSource::Function(item) => item_file(item),
                _ => None,
            },
            Binding::Class(c) => item_file(self.classes[c].item),
            Binding::Alias(item) => item_file(item),
            _ => None,
        }
    }

    /// An export linked to a type whose name has since been given to a
    /// value too (`interface Buffer` and `var Buffer`): the value, with the
    /// type in `type_scope`. Whether it changed.
    fn upgrade_export(&mut self, key: &(String, String), now: Option<Binding>) -> bool {
        let (Some(old), Some(now)) = (self.module_exports.get(key).copied(), now) else {
            return false;
        };
        let type_only = matches!(old, Binding::Interface(_) | Binding::Alias(_));
        let value_only = matches!(
            now,
            Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
        );
        if !type_only || !value_only {
            return false;
        }
        let tk = if key.0.is_empty() {
            key.1.clone()
        } else {
            format!("{}.{}", key.0, key.1)
        };
        self.type_scope.entry(tk).or_insert(old);
        self.module_exports.insert(key.clone(), now);
        true
    }

    /// Declares the names imported from TS files (types after the first
    /// pass, then functions and variables); `report` reports what is missing.
    fn link_imports_pass(&mut self, report: bool) -> bool {
        let mut progress = false;
        let module = self.module;
        for d in self.ts_imports.clone() {
            let target = d.module_ns.clone().expect("TS import");
            let qualify = |local: &str| {
                if d.ns.is_empty() {
                    local.to_string()
                } else {
                    format!("{}.{local}", d.ns)
                }
            };
            let mut links: Vec<(ast::Ident, String)> = d
                .names
                .iter()
                .map(|n| (n.local.clone(), n.imported.name.clone()))
                .collect();
            if let Some(local) = &d.default {
                links.push((local.clone(), "default".to_string()));
            }
            if let Some(local) = &d.namespace {
                let qname = qualify(&local.name);
                let key = (d.ns.clone(), qname.clone());
                if self.linked_imports.insert(key) {
                    let i = module
                        .namespaces
                        .iter()
                        .position(|n| *n == target)
                        .expect("module namespace");
                    let name = ast::Ident {
                        name: qname.clone(),
                        span: local.span,
                    };
                    self.imported_locals.insert(qname);
                    self.declare_module_name(&name, Binding::Namespace(i));
                    progress = true;
                }
            }
            for (local, imported) in links {
                let qname = qualify(&local.name);
                let key = (d.ns.clone(), qname.clone());
                if self.linked_imports.contains(&key) {
                    // Linked to a type whose module has since declared a
                    // value of that name: the value, with the type.
                    let now = self.resolve_export(&target, &imported);
                    let mine = self.module_scope.get(&qname).copied();
                    if let (Some(v), Some(t)) = (now, mine) {
                        if matches!(t, Binding::Interface(_) | Binding::Alias(_))
                            && matches!(
                                v,
                                Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
                            )
                            && !self.type_scope.contains_key(&qname)
                        {
                            self.type_scope.insert(qname.clone(), t);
                            self.module_scope.insert(qname.clone(), v);
                            progress = true;
                        }
                    }
                    continue;
                }
                match self.resolve_export(&target, &imported) {
                    Some(b) => {
                        self.linked_imports.insert(key);
                        let name = ast::Ident {
                            name: qname.clone(),
                            span: local.span,
                        };
                        // (With the type of that name, if it is another.)
                        let ty_key = if target.is_empty() {
                            imported.clone()
                        } else {
                            format!("{target}.{imported}")
                        };
                        if let Some(&t) = self.type_scope.get(&ty_key) {
                            self.type_scope.insert(qname.clone(), t);
                        }
                        // An import hides a global of another file of that name
                        // (`import process from "process"` with a global
                        // `process`), as in a TypeScript module.
                        if let Some(old) = self.module_scope.get(&qname).copied() {
                            if self.binding_file(old).is_some_and(|f| f != local.span.file) {
                                self.module_scope.remove(&qname);
                            }
                        }
                        self.imported_locals.insert(qname);
                        self.declare_module_name(&name, b);
                        progress = true;
                    }
                    None if report => {
                        self.error(
                            codes::NO_EXPORT,
                            format!("module `{}` has no export named `{imported}`", d.source),
                            local.span,
                        );
                        let q = ast::Ident {
                            name: qname,
                            span: local.span,
                        };
                        self.fail_import(&q);
                    }
                    None => {}
                }
            }
        }
        progress
    }

    fn declare_module_name(&mut self, name: &ast::Ident, binding: Binding) {
        // Declarations may shadow global host functions, but not imports.
        let shadows_host = matches!(
            self.module_scope.get(&name.name),
            Some(Binding::Host(h)) if self.hosts[h.0 as usize].module.is_none()
        );
        if self.merge_namespace(name, binding) {
            return;
        }
        let new_prelude = self.in_prelude(name.span);
        let top_level = !name.name.contains('.') && !name.name.starts_with('#');
        if self.module_scope.contains_key(&name.name) && !shadows_host && top_level {
            // User declarations shadow the prelude's: user code sees the
            // user's, prelude code (and the compiler) the prelude's.
            let key = format!("{}.{}", namespace::PRELUDE_NS, name.name);
            let old_prelude = self.prelude_names.contains(&name.name);
            if !self.module_scope.contains_key(&key) && old_prelude != new_prelude {
                if new_prelude {
                    self.module_scope.insert(key, binding);
                } else {
                    let old = self.module_scope.insert(name.name.clone(), binding);
                    self.module_scope.insert(key, old.expect("checked above"));
                    self.prelude_names.remove(&name.name);
                }
                return;
            }
        }
        // A type and a value of one name (as TypeScript allows): the type
        // goes to `type_scope`.
        let type_only = |b: &Binding| matches!(b, Binding::Interface(_) | Binding::Alias(_));
        let value_only = |b: &Binding| {
            matches!(
                b,
                Binding::Global { .. } | Binding::Func(_) | Binding::Host(_)
            )
        };
        if let Some(old) = self.module_scope.get(&name.name).copied() {
            if type_only(&old) && value_only(&binding) && !self.type_scope.contains_key(&name.name)
            {
                self.type_scope.insert(name.name.clone(), old);
                self.module_scope.insert(name.name.clone(), binding);
                return;
            }
            if value_only(&old) && type_only(&binding) && !self.type_scope.contains_key(&name.name)
            {
                self.type_scope.insert(name.name.clone(), binding);
                return;
            }
        }
        // A module's own declaration hides a global declaration file's (as
        // in a TypeScript module: `const URL = "..."`).
        if let Some(old) = self.module_scope.get(&name.name).copied() {
            let globals = &self.module.global_files;
            if !globals.contains(&name.span.file)
                && self.binding_file(old).is_some_and(|f| globals.contains(&f))
            {
                self.module_scope.insert(name.name.clone(), binding);
                return;
            }
            // (And the other way round: the global declaration comes later.)
            if globals.contains(&name.span.file)
                && (self.imported_locals.contains(&name.name)
                    || self
                        .binding_file(old)
                        .is_some_and(|f| !globals.contains(&f)))
            {
                return;
            }
        }
        if self.module_scope.contains_key(&name.name) && !shadows_host {
            self.error(
                codes::DUPLICATE,
                format!("`{}` is declared more than once", name.name),
                name.span,
            );
            return;
        }
        self.module_scope.insert(name.name.clone(), binding);
        if new_prelude && top_level {
            self.prelude_names.insert(name.name.clone());
        }
    }

    /// Checks the module's top-level statements as the init function.
    fn check_init(&mut self) {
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
        ctx.boxed_names = closure::boxed_names(&[], &top);
        // (Module variables functions of the module assign, too: not
        // narrowed by their initializers, as in TypeScript.)
        let functions = module.items.iter().filter_map(|i| match i {
            ast::Item::Function(f) => Some(f),
            _ => None,
        });
        ctx.closure_assigned = closure::closure_assigned_by(&top, functions);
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
        self.init_range(&mut ctx, 0, module.items.len(), &mut body);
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
            if let Some(outer) = self.end_resumable(&mut ctx, Ty::Undefined, f.clone()) {
                f = outer;
            }
        }
        if f.locals.is_empty() {
            f.locals = ctx.locals;
        }
        self.init = Some(f);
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
        if self.late_sigs.is_empty() {
            return;
        }
        let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.late_sigs)
            .into_iter()
            .partition(|&(_, _, ready)| ready <= index);
        self.late_sigs = later;
        for (id, item, _) in now {
            self.resolve_late_sig(id, item);
        }
    }

    /// Resolves the signature of function `id` (module item `item`) that
    /// waited (see `late_sigs`).
    fn resolve_late_sig(&mut self, id: FuncId, item: usize) {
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
    fn self_referring_type(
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
                let name = name.clone();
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
        ty.filter(|t| *t != Ty::Error && t.is_value())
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

    /// Checks `using x = init` / `await using x = init` followed by `rest` in
    /// the same block: binds `const x = init`, then checks `try { rest }
    /// finally { dispose(x) }`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn check_using_chain(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        ty: Option<&ast::TypeExpr>,
        init: &ast::Expr,
        is_async: bool,
        span: Span,
        rest: &[ast::Stmt],
        out: &mut Vec<hir::Stmt>,
    ) {
        let decl = ast::Stmt {
            kind: ast::StmtKind::Let {
                kind: ast::LetKind::Const,
                name: name.clone(),
                ty: ty.cloned(),
                init: Some(init.clone()),
            },
            span,
        };
        self.check_stmt(ctx, &decl, out);
        let finally = self.build_dispose_block(ctx, name, is_async, span);
        let try_stmt = ast::Stmt {
            kind: ast::StmtKind::Try {
                body: ast::Block {
                    stmts: rest.to_vec().into(),
                    span,
                },
                catch: None,
                finally: Some(finally),
            },
            span,
        };
        self.check_stmt(ctx, &try_stmt, out);
    }

    fn type_has_method(&mut self, ty: Ty, name: &str) -> bool {
        if let Some(c) = self.class_index(ty) {
            return self.classes[c].method(name).is_some() || self.classes[c].field(name).is_some();
        }
        if ty.is_structural() {
            if let Some(m) = self.members_of(ty) {
                return m.methods.iter().any(|x| x.0 == name)
                    || m.fields.iter().any(|x| x.0 == name);
            }
        }
        false
    }

    fn build_dispose_block(
        &mut self,
        ctx: &mut FnCtx,
        name: &ast::Ident,
        is_async: bool,
        span: Span,
    ) -> ast::Block {
        let res_ty = match self.resolve_name(ctx, &name.name) {
            Some(Binding::Local { id, .. }) => ctx.locals[id.0 as usize].ty,
            Some(Binding::Global { id, .. }) => self.globals[id.0 as usize].ty.unwrap_or(Ty::Error),
            _ => Ty::Error,
        };
        if res_ty == Ty::Error || res_ty == Ty::Null || res_ty == Ty::Undefined {
            return ast::Block {
                stmts: Vec::new().into(),
                span,
            };
        }
        let non_null = res_ty.non_null();
        let (method_name, do_await) = if is_async {
            if self.type_has_method(non_null, "@@asyncDispose") {
                ("@@asyncDispose", true)
            } else if self.type_has_method(non_null, "@@dispose") {
                ("@@dispose", false)
            } else {
                self.error(
                    codes::TYPE_MISMATCH,
                    format!(
                        "`await using` requires `[Symbol.asyncDispose]()` or `[Symbol.dispose]()`, \
                         not `{res_ty}`"
                    ),
                    span,
                );
                return ast::Block {
                    stmts: Vec::new().into(),
                    span,
                };
            }
        } else if self.type_has_method(non_null, "@@dispose") {
            ("@@dispose", false)
        } else {
            self.error(
                codes::TYPE_MISMATCH,
                format!("`using` requires `[Symbol.dispose]()`, not `{res_ty}`"),
                span,
            );
            return ast::Block {
                stmts: Vec::new().into(),
                span,
            };
        };
        let ex = |kind| ast::Expr { kind, span };
        let var_ref = ex(ast::ExprKind::Ident(name.clone()));
        let call = ex(ast::ExprKind::Call {
            optional: false,
            callee: Box::new(ex(ast::ExprKind::Member {
                object: Box::new(var_ref.clone()),
                property: ast::Ident {
                    name: method_name.into(),
                    span,
                },
                optional: false,
            })),
            type_args: Vec::new(),
            args: Vec::new(),
        });
        let dispose_expr = if do_await {
            ex(ast::ExprKind::Await(Box::new(call)))
        } else {
            call
        };
        let dispose_stmt = ast::Stmt {
            kind: ast::StmtKind::Expr(dispose_expr),
            span,
        };
        let stmts = if res_ty.is_nullable() {
            let not_null = ex(ast::ExprKind::Binary {
                op: ast::BinaryOp::LooseNe,
                lhs: Box::new(var_ref),
                rhs: Box::new(ex(ast::ExprKind::Null)),
            });
            vec![ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: not_null,
                    then: Box::new(dispose_stmt),
                    else_: None,
                },
                span,
            }]
        } else {
            vec![dispose_stmt]
        };
        ast::Block {
            stmts: stmts.into(),
            span,
        }
    }

    /// Checks module item `index` as part of the init function.
    fn init_item(&mut self, ctx: &mut FnCtx, index: usize, body: &mut Vec<hir::Stmt>) {
        let module = self.module;
        let item = &module.items[index];
        self.ns = self.item_ns(index);
        if let ast::Item::Class(c) = item {
            self.init_statics(ctx, c, body);
            return;
        }
        let ast::Item::Stmt(stmt) = item else {
            return;
        };
        if let ast::StmtKind::Let {
            kind,
            name,
            ty,
            init,
        } = &stmt.kind
        {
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
                    ctx.evolving.push((evolve::Slot::Global(id), at));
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
                    let assigned = ctx.closure_assigned.contains(&name.name);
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
                    self.check_storable(&e, ty.as_ref().map(|t| t.span()).unwrap_or(name.span));
                    e
                }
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

    /// Initializes the static fields of a class in the module init code.
    fn init_statics(&mut self, ctx: &mut FnCtx, c: &ast::ClassDecl, body: &mut Vec<hir::Stmt>) {
        let Some(Binding::Class(idx)) = self.decl_binding(&c.name) else {
            return;
        };
        self.init_statics_for(ctx, idx, c, body);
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
                let Some(init) = &f.init else {
                    this.uninitialized(&f.name);
                    continue;
                };
                let declared = this.globals[global.0 as usize].ty;
                let saved = ctx.class_scope.replace(idx);
                let value = match declared {
                    Some(t) => this.check_expr_coerce(ctx, init, t),
                    None => {
                        let e = this.check_expr(ctx, init, None);
                        this.check_storable(&e, f.name.span);
                        e
                    }
                };
                ctx.class_scope = saved;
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
    fn static_blocks(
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
            let s = ast::Stmt {
                kind: ast::StmtKind::Block(block.clone()),
                span: block.span,
            };
            self.check_stmt(ctx, &s, body);
            ctx.class_scope = saved;
        }
    }

    /// `switch`: the discriminant is evaluated once and compared with the
    /// case values in order (`===`) to find where to enter; clause `k` then
    /// runs when the entry is at or before it, so control falls through
    /// until a `break`, which leaves the labeled block.
    fn check_switch(
        &mut self,
        ctx: &mut FnCtx,
        disc: &ast::Expr,
        cases: &[ast::SwitchCase],
        names: Vec<String>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        let label = self.new_label();
        for name in names {
            ctx.labels.push(Label {
                name: Some(name),
                id: label,
                is_loop: false,
                is_switch: false,
            });
        }
        ctx.labels.push(Label {
            name: None,
            id: label,
            is_loop: false,
            is_switch: true,
        });
        ctx.scopes.push(HashMap::default());
        let mut body = Vec::new();
        let d = self.check_expr(ctx, disc, None);
        let d_local = ctx.add_local("#switch", d.ty);
        let n = cases.len();
        let entry = cases.iter().position(|c| c.test.is_none()).unwrap_or(n);
        let i_local = ctx.add_local("#case", Ty::I32);
        for (name, id) in [("#switch", d_local), ("#case", i_local)] {
            ctx.scopes
                .last_mut()
                .expect("scope")
                .insert(name.to_string(), Binding::Local { id, mutable: true });
        }
        body.push(hir::Stmt::Let {
            local: d_local,
            init: d,
        });
        body.push(hir::Stmt::Let {
            local: i_local,
            init: hir::Expr {
                kind: ExprKind::Const(hir::Const::I32(entry as i32)),
                ty: Ty::I32,
                span,
            },
        });
        let e = |kind| ast::Expr { kind, span };
        let ident = |n: &str| {
            e(ast::ExprKind::Ident(ast::Ident {
                name: n.to_string(),
                span,
            }))
        };
        let number = |k: usize| {
            e(ast::ExprKind::Number {
                value: k as f64,
                is_int: true,
            })
        };
        let set_case = |k: usize| ast::Stmt {
            kind: ast::StmtKind::Expr(e(ast::ExprKind::Assign {
                op: None,
                target: Box::new(ident("#case")),
                value: Box::new(number(k)),
            })),
            span,
        };
        // if (#switch === c0) #case = 0; else if (#switch === c1) ...
        let mut chain: Option<ast::Stmt> = None;
        for (k, c) in cases.iter().enumerate().rev() {
            let Some(test) = &c.test else { continue };
            chain = Some(ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: e(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Eq,
                        lhs: Box::new(ident("#switch")),
                        rhs: Box::new(test.clone()),
                    }),
                    then: Box::new(set_case(k)),
                    else_: chain.map(Box::new),
                },
                span,
            });
        }
        if let Some(chain) = chain {
            self.check_stmt(ctx, &chain, &mut body);
        }
        // `switch (x.kind)` on a discriminated union: clause k is entered
        // from one of the cases 0..=k, so `x` is narrowed to the members
        // matching them (not when a `default` is among them).
        let disc_path = match &disc.kind {
            ast::ExprKind::Member {
                object,
                property,
                optional: false,
            } => self
                .path_of(ctx, object)
                .filter(|(_, t)| t.is_union())
                .map(|(key, ty)| (key, ty, property.name.clone())),
            _ => None,
        };
        // `switch (x)` where `x` has literal types (`"up" | "down"`), or is
        // a `string` or `number`: in the same way, `x` is narrowed to the
        // values of the cases (as `x === "up"` narrows it).
        let lit_path = match disc_path {
            Some(_) => None,
            None => self.path_of(ctx, disc).filter(|(_, t)| {
                t.members()
                    .iter()
                    .any(|m| m.is_literal() || matches!(*m, Ty::Str | Ty::F64))
            }),
        };
        let lit_of = |c: &hir::Const| match c {
            hir::Const::Str(s) => Some(hir::Lit::Str(s.clone())),
            hir::Const::F64(x) => Some(hir::Lit::num(*x)),
            hir::Const::Bool(b) => Some(hir::Lit::Bool(*b)),
            _ => None,
        };
        // (The `default` clause is entered with the values no case has:
        // the members left, `never` when the cases cover them all, as in
        // TypeScript.)
        let tests: Vec<Option<hir::Const>> = cases
            .iter()
            .filter_map(|c| c.test.as_ref())
            .map(|t| self.const_of(ctx, t))
            .collect();
        let all_tests: Option<Vec<hir::Const>> = tests.into_iter().collect();
        let or_never = |t: Ty| if t.members().is_empty() { Ty::Never } else { t };
        let disc_rest = disc_path.as_ref().and_then(|(_, ty, prop)| {
            let mut rem = *ty;
            for v in all_tests.as_ref()? {
                rem = self.discriminate_out(rem, prop, v).unwrap_or(rem);
            }
            Some(rem)
        });
        let lit_rest = lit_path.as_ref().and_then(|(_, ty)| {
            let lits: Vec<hir::Lit> = all_tests
                .as_ref()?
                .iter()
                .map(lit_of)
                .collect::<Option<_>>()?;
            Some(narrow::without_lits(*ty, &lits))
        });
        // (Each case entering a clause: `None` for `default`.)
        let mut entered: Vec<Option<Option<hir::Const>>> = Vec::new();
        // if (#case <= k) { clause k }
        for (k, c) in cases.iter().enumerate() {
            entered.push(c.test.as_ref().map(|t| self.const_of(ctx, t)));
            let narrowing = disc_path.as_ref().and_then(|(key, ty, prop)| {
                let mut members = Vec::new();
                for v in &entered {
                    let Some(v) = v else {
                        members.push(disc_rest?);
                        continue;
                    };
                    let t = self.discriminate(*ty, prop, v.as_ref()?, true)?;
                    members.push(t);
                }
                let members: Vec<Ty> = members.into_iter().filter(|t| *t != Ty::Never).collect();
                Some((key.clone(), or_never(Ty::union(members))))
            });
            let narrowing = narrowing.or_else(|| {
                let (key, ty) = lit_path.as_ref()?;
                let mut members = Vec::new();
                for v in &entered {
                    let Some(v) = v else {
                        members.push(lit_rest?);
                        continue;
                    };
                    let l = lit_of(v.as_ref()?)?;
                    if ty
                        .members()
                        .iter()
                        .any(|m| Ty::lit(l.clone()).lit_within(*m))
                    {
                        members.push(Ty::lit(l));
                    }
                }
                let members: Vec<Ty> = members.into_iter().filter(|t| *t != Ty::Never).collect();
                Some((key.clone(), or_never(Ty::union(members))))
            });
            let saved = narrowing
                .as_ref()
                .map(|(key, _)| (key.clone(), ctx.narrow.get(key).copied()));
            if let Some((key, t)) = narrowing {
                ctx.narrow.insert(key, t);
            }
            let clause = ast::Stmt {
                kind: ast::StmtKind::If {
                    cond: e(ast::ExprKind::Binary {
                        op: ast::BinaryOp::Le,
                        lhs: Box::new(ident("#case")),
                        rhs: Box::new(number(k)),
                    }),
                    then: Box::new(ast::Stmt {
                        kind: ast::StmtKind::Block(ast::Block {
                            stmts: c.body.clone().into(),
                            span,
                        }),
                        span,
                    }),
                    else_: None,
                },
                span,
            };
            // With a `default`, the entry is always at or before the last
            // clause, which therefore always runs.
            let clause = match clause.kind {
                ast::StmtKind::If { then, .. } if entry < n && k == n - 1 => *then,
                _ => clause,
            };
            self.check_stmt(ctx, &clause, &mut body);
            // A clause that cannot fall through: the next one is entered
            // only from its own case.
            let then = match body.last() {
                Some(hir::Stmt::If { then, .. }) => Some(&then[..]),
                Some(hir::Stmt::Block(b)) => Some(&b[..]),
                _ => None,
            };
            if then.is_some_and(|t| ends_clause(t, label)) {
                entered.clear();
            }
            if let Some((key, old)) = saved {
                match old {
                    Some(t) => ctx.narrow.insert(key, t),
                    None => ctx.narrow.remove(&key),
                };
            }
        }
        // Cases for every member of a discriminated union, without a
        // `default`: as in TypeScript, the end of the switch is not reached
        // unless a clause leaves it (for the types; a value outside its type
        // continues after the switch, as in JavaScript).
        if entry == n {
            let tests: Vec<Option<hir::Const>> = cases
                .iter()
                .map(|c| c.test.as_ref().and_then(|t| self.const_of(ctx, t)))
                .collect();
            let exhaustive = match (&disc_path, &lit_path) {
                (Some((_, ty, prop)), _) => ty.members().iter().all(|m| {
                    self.discriminants
                        .get(&(*m, prop.clone()))
                        .is_some_and(|vs| vs.iter().all(|v| tests.contains(&Some(v.clone()))))
                }),
                // (Or the discriminant's type, `switch (phase())`.)
                (None, lit) => {
                    let ty = match lit {
                        Some((_, ty)) => *ty,
                        None => ctx.locals[d_local.0 as usize].ty,
                    };
                    let lits: Vec<hir::Lit> = tests.iter().flatten().filter_map(lit_of).collect();
                    ty.members().iter().all(|m| {
                        m.literals()
                            .is_some_and(|(_, vs)| vs.iter().all(|v| lits.contains(v)))
                    })
                }
            };
            if exhaustive {
                body.push(hir::Stmt::Exhausted);
            }
        }
        ctx.scopes.pop();
        ctx.labels.retain(|l| l.id != label);
        out.push(hir::Stmt::Labeled { label, body });
    }

    fn needs_type_or_value(&mut self, name: &ast::Ident) {
        self.error(
            codes::CANNOT_INFER,
            format!("`{}` needs a type annotation or a value", name.name),
            name.span,
        );
    }

    /// Declares the local of a `let`, `const` or `var` (in the function's
    /// scope).
    fn declare_let(
        &mut self,
        ctx: &mut FnCtx,
        kind: ast::LetKind,
        name: &ast::Ident,
        local: LocalId,
    ) {
        let binding = Binding::Local {
            id: local,
            mutable: kind != ast::LetKind::Const,
        };
        if kind == ast::LetKind::Var {
            ctx.var_locals.insert(local);
            let scope = ctx.var_scope.min(ctx.scopes.len() - 1);
            ctx.scopes[scope].insert(name.name.clone(), binding);
        } else {
            self.declare_local(ctx, name, binding);
        }
    }

    fn uninitialized(&mut self, name: &ast::Ident) {
        self.diags.push(
            Diagnostic::error(
                codes::NOT_IMPLEMENTED,
                format!(
                    "declaring `{}` without an initializer is not implemented yet",
                    name.name
                ),
            )
            .with_span(name.span)
            .with_help("give the variable an initial value"),
        );
    }

    /// Variables cannot hold `void` / `never` values.
    fn check_storable(&mut self, e: &hir::Expr, span: Span) {
        if e.ty == Ty::Void {
            self.error(
                codes::TYPE_MISMATCH,
                "a `void` value cannot be stored in a variable",
                span,
            );
        }
    }

    /// Checks a function body on demand. `call_span` is the call that
    /// needs the function's return type, if any.
    fn ensure_checked(&mut self, id: FuncId, call_span: Option<Span>) {
        let info = &self.funcs[id.0 as usize];
        match info.state {
            CheckState::Done => return,
            CheckState::InProgress => {
                if info.ret.is_none() && info.type_params.is_empty() {
                    self.funcs[id.0 as usize].ret = Some(Ty::Never);
                    self.rec_guess.insert(id);
                    return;
                }
                if info.ret.is_none() {
                    let name = info.name.clone();
                    self.diags.push(
                        Diagnostic::error(
                            codes::NEEDS_RETURN_TYPE,
                            format!("function `{name}` needs an explicit return type"),
                        )
                        .with_span(call_span.unwrap_or_default())
                        .with_note(format!(
                            "`{name}` is called recursively before its return type is known"
                        )),
                    );
                    self.funcs[id.0 as usize].ret = Some(Ty::Error);
                }
                return;
            }
            CheckState::Pending => {}
        }
        // (Its signature first, when it waited for others' results: the
        // body is checked with its parameters' types.)
        if let Some(i) = self.late_sigs.iter().position(|e| e.0 == id) {
            let (_, item, _) = self.late_sigs.remove(i);
            self.resolve_late_sig(id, item);
        }
        self.funcs[id.0 as usize].state = CheckState::InProgress;
        let n_diags = self.diags.len();
        let site = self.inst_sites.get(&id).copied();
        let outer_site = std::mem::replace(&mut self.site, site);
        let fn_depth = self
            .func_inst_depth
            .get(&id)
            .copied()
            .or_else(|| {
                self.funcs[id.0 as usize]
                    .class_scope
                    .and_then(|c| self.class_inst_depth.get(&c).copied())
            })
            .unwrap_or(0);
        let next_depth = self.inst_depth.max(fn_depth);
        let outer_depth = std::mem::replace(&mut self.inst_depth, next_depth);
        let ret_before = self.funcs[id.0 as usize].ret;
        let env = self.funcs[id.0 as usize].type_args.clone();
        let ns = self.func_ns(id);
        let locals = std::mem::take(&mut self.local_types);
        self.with_ns(ns, |this| {
            this.with_type_env(&env, |this| this.check_function_body(id))
        });
        self.local_types = locals;
        self.inst_depth = outer_depth;
        self.site = outer_site;
        if let Some(site) = site {
            let name = self.funcs[id.0 as usize].name.clone();
            let prelude = &self.module.prelude_files;
            for d in self.diags.iter_mut().skip(n_diags) {
                if d.span.is_some_and(|s| prelude.contains(&s.file)) {
                    d.span = Some(site);
                    d.notes.push(format!("in `{name}` (the standard library)"));
                }
            }
        }
        // (Not an instance of a generic, which a failed trial may have
        // made with types of its own.)
        if self.spec_depth > 0 && site.is_none() && self.funcs[id.0 as usize].type_args.is_empty() {
            let body = self.diags.split_off(n_diags);
            self.body_diags.extend(body);
        }
        if !self.rec_guess.is_empty() {
            self.guess_dependents.push((id, ret_before));
        }
    }

    /// Records where instance `id` (created for a use at `span`) is first
    /// needed: `span` itself in user code, or the site of the prelude
    /// instance being checked.
    pub(crate) fn record_site(&mut self, id: FuncId, span: Span) {
        let prelude = &self.module.prelude_files;
        let site = if prelude.contains(&span.file) {
            self.site
        } else {
            Some(span)
        };
        if let Some(site) = site {
            self.inst_sites.insert(id, site);
        }
    }

    fn check_function_body(&mut self, id: FuncId) {
        if let Some((source, mode)) = self.resumable_item(id) {
            let f = self.check_resumable(id, source, mode);
            self.finish_generator(id, f);
            return;
        }
        let module = self.module;
        if let FuncSource::Function(i) = self.funcs[id.0 as usize].source {
            if let ast::Item::Function(f) = &module.items[i] {
                if f.native.is_some() {
                    self.native_body(id, f);
                    return;
                }
            }
        }
        let info = &self.funcs[id.0 as usize];
        let (this_class, class_scope) = (info.this_class, info.class_scope);
        let (fparams, fret, fbody, fname, fspan) = match info.source {
            FuncSource::Function(i) => {
                let ast::Item::Function(f) = &module.items[i] else {
                    unreachable!()
                };
                (&f.params, f.ret.as_ref(), &f.body, f.name.clone(), f.span)
            }
            FuncSource::Method { class, method } => {
                let ast::Item::Class(c) = &module.items[self.classes[class].item] else {
                    unreachable!()
                };
                let m = &c.methods[method];
                (
                    &m.params,
                    m.ret.as_ref(),
                    m.body.as_ref().expect("concrete method"),
                    m.name.clone(),
                    m.span,
                )
            }
            FuncSource::Ctor { class } => {
                let f = self.check_ctor(id, class);
                let info = &mut self.funcs[id.0 as usize];
                info.state = CheckState::Done;
                info.hir = Some(f);
                return;
            }
            FuncSource::Abstract => unreachable!("abstract stubs are built when declared"),
            FuncSource::Defaults {
                target,
                provided,
                from,
            } => {
                let f = self.check_defaults(id, target, provided, from);
                let info = &mut self.funcs[id.0 as usize];
                info.state = CheckState::Done;
                info.hir = Some(f);
                return;
            }
        };
        let _ = fret;
        self.check_param_order(fparams);
        if this_class.is_some() && fparams.last().is_some_and(|p| p.rest) {
            self.rest_methods.push(id);
        }
        let mut ret_mode = match self.funcs[id.0 as usize].ret {
            Some(t) => RetMode::Known(t),
            None => RetMode::Infer(None),
        };
        let display_name = self.funcs[id.0 as usize].name.clone();
        let before = self.diags.len();
        let (ctx, params, body, ret) = loop {
            let mut ctx = self.method_ctx(this_class, class_scope, ret_mode);
            ctx.boxed_names = closure::boxed_names(fparams, &fbody.stmts);
            ctx.closure_assigned = closure::closure_assigned(&fbody.stmts);
            ctx.assigned_names = Some(narrow::assigned_paths(&fbody.stmts).0);
            let mut params: Vec<LocalId> = if this_class.is_some() {
                vec![LocalId(0)]
            } else {
                Vec::new()
            };
            let func_param_tys = self.funcs[id.0 as usize].params.clone();
            let mut inner_defaults: Vec<Option<Ty>> = Vec::with_capacity(fparams.len());
            let rest_arity = self.rest_arity.get(&id).copied();
            // (A version for no rest arguments has no type for the rest
            // parameter.)
            let pad = std::iter::repeat_n(&Ty::Error, usize::from(rest_arity == Some(0)));
            for (i, (p, &ty)) in fparams
                .iter()
                .zip(func_param_tys.iter().chain(pad))
                .enumerate()
            {
                if let Some(n) = rest_arity.filter(|_| i + 1 == fparams.len()) {
                    // One parameter per rest argument (see `restspec`).
                    inner_defaults.push(None);
                    for (k, &ty) in func_param_tys[i..i + n].iter().enumerate() {
                        let hidden = ast::Ident {
                            name: format!("#rest{k}"),
                            span: p.name.span,
                        };
                        let local = ctx.add_local(&hidden.name, ty);
                        params.push(local);
                        self.declare_local(
                            &mut ctx,
                            &hidden,
                            Binding::Local {
                                id: local,
                                mutable: false,
                            },
                        );
                    }
                    ctx.rest_spec = Some((p.name.name.clone(), n));
                } else if defaults::has_required_after(fparams, i) && ty != Ty::Error {
                    inner_defaults.push(Some(ty.without(Ty::Undefined)));
                    let hidden = ast::Ident {
                        name: format!("#default{i}"),
                        span: p.name.span,
                    };
                    let local = ctx.add_local(&hidden.name, ty);
                    params.push(local);
                    self.declare_local(
                        &mut ctx,
                        &hidden,
                        Binding::Local {
                            id: local,
                            mutable: true,
                        },
                    );
                } else {
                    inner_defaults.push(None);
                    let local = ctx.add_local(&p.name.name, ty);
                    params.push(local);
                    self.declare_local(
                        &mut ctx,
                        &p.name,
                        Binding::Local {
                            id: local,
                            mutable: true,
                        },
                    );
                }
            }
            let mut body = Vec::new();
            ctx.scopes.push(HashMap::default());
            ctx.var_scope = ctx.scopes.len() - 1;
            self.param_defaults(&mut ctx, fparams, &inner_defaults, &mut body);
            self.param_patterns(&mut ctx, fparams, &mut body);
            self.check_stmts(&mut ctx, &fbody.stmts, &mut body);
            match self.finish_ret(&ctx, &mut body, &fname.name, fname.span) {
                Ok(ret) if self.rec_guess.remove(&id) => {
                    // Recursive: check again with the inferred type, as
                    // well as the functions checked with the guess.
                    self.drop_diags(before, Some(fspan));
                    for (d, ret_before) in std::mem::take(&mut self.guess_dependents) {
                        if d != id {
                            let span = self.funcs[d.0 as usize].hir.as_ref().map(|h| h.span);
                            if span.is_some() {
                                self.drop_diags(before, span);
                            }
                            let info = &mut self.funcs[d.0 as usize];
                            info.state = CheckState::Pending;
                            info.ret = ret_before;
                            info.hir = None;
                        }
                    }
                    if ret == Ty::Never {
                        self.diags.push(
                            Diagnostic::error(
                                codes::NEEDS_RETURN_TYPE,
                                format!("function `{}` needs an explicit return type", fname.name),
                            )
                            .with_span(fname.span)
                            .with_note("its return type cannot be inferred: every `return` calls it recursively"),
                        );
                        self.funcs[id.0 as usize].ret = Some(Ty::Error);
                        ret_mode = RetMode::Known(Ty::Error);
                    } else {
                        self.funcs[id.0 as usize].ret = Some(ret);
                        ret_mode = RetMode::Known(ret);
                    }
                }
                Ok(ret) => break (ctx, params, body, ret),
                Err(ret) => {
                    // Check again with the widened type.
                    self.drop_diags(before, Some(fspan));
                    ret_mode = RetMode::Known(ret);
                }
            }
        };
        let info = &mut self.funcs[id.0 as usize];
        info.ret = Some(ret);
        info.state = CheckState::Done;
        info.hir = Some(hir::Function {
            name: display_name,
            params,
            ret,
            locals: ctx.locals,
            body,
            span: fspan,
            captures: None,
        });
    }

    fn declare_local(&mut self, ctx: &mut FnCtx, name: &ast::Ident, binding: Binding) {
        let dup_param = !ctx.is_init
            && !name.name.starts_with('#')
            && ctx.scopes.len() >= 2
            && ctx.scopes.len() - 1 == ctx.var_scope
            && ctx.scopes[ctx.var_scope - 1].contains_key(&name.name);
        let scope = ctx.scopes.last_mut().expect("scope");
        if dup_param || scope.contains_key(&name.name) {
            self.error(
                codes::DUPLICATE,
                format!("`{}` is declared more than once", name.name),
                name.span,
            );
            return;
        }
        scope.insert(name.name.clone(), binding);
    }

    /// Resolves a type annotation inside a function body: `typeof x` may
    /// name a local variable (of this function or an enclosing one).
    pub(crate) fn resolve_type_in(&mut self, ctx: &FnCtx, t: &ast::TypeExpr) -> Ty {
        if !typeops::has_typeof(t) {
            return self.resolve_type(t);
        }
        let locals = self.typeof_locals_of(ctx);
        let saved = std::mem::replace(&mut self.typeof_locals, locals);
        let ty = self.resolve_type(t);
        self.typeof_locals = saved;
        ty
    }

    /// The local variables `typeof x` may name in a function body (of this
    /// function or an enclosing one), with their types.
    pub(crate) fn typeof_locals_of(&self, ctx: &FnCtx) -> HashMap<String, Ty> {
        let mut locals = HashMap::default();
        for c in self.outer.iter().chain([ctx]) {
            for scope in &c.scopes {
                for (name, b) in scope {
                    match b {
                        Binding::Local { id, .. } => {
                            let ty = c.locals[id.0 as usize].ty;
                            locals.insert(name.clone(), ty);
                        }
                        _ => {
                            locals.remove(name);
                        }
                    }
                }
            }
        }
        locals
    }

    /// The type of module variable `id` declared without a type, for
    /// `typeof`, before its initializer is checked: its initializer's type,
    /// found by a probe (`None` when it has none, or refers to itself).
    /// `const_only`: for `const` declarations only (whose type is that of
    /// the initializer, unlike an evolving `let`).
    pub(crate) fn global_type_on_demand(&mut self, id: GlobalId, const_only: bool) -> Option<Ty> {
        let span = self.globals[id.0 as usize].span;
        let module = self.module;
        // A declared type not resolved yet (named by `typeof` in an
        // earlier declaration).
        let declared = module.items.iter().enumerate().find_map(|(k, i)| match i {
            ast::Item::Stmt(ast::Stmt {
                kind: ast::StmtKind::Let { ty: Some(t), .. },
                span: s,
            }) if *s == span => Some((k, t)),
            _ => None,
        });
        if let Some((k, t)) = declared {
            if !self.typeof_pending.insert(id) {
                return None;
            }
            let ns = self.item_ns(k);
            let ty = self.with_ns(ns, |this| this.resolve_type(t));
            self.typeof_pending.remove(&id);
            self.globals[id.0 as usize].ty = Some(ty);
            return Some(ty).filter(|t| *t != Ty::Error);
        }
        let (init, kind) = module.items.iter().find_map(|i| match i {
            ast::Item::Stmt(ast::Stmt {
                kind:
                    ast::StmtKind::Let {
                        init: Some(e),
                        ty: None,
                        kind,
                        ..
                    },
                span: s,
            }) if *s == span => Some((e, *kind)),
            _ => None,
        })?;
        if const_only && kind != ast::LetKind::Const {
            return None;
        }
        if let Some(&t) = self.on_demand_types.get(&id) {
            return Some(t);
        }
        if !self.typeof_pending.insert(id) {
            return None;
        }
        // (Imported functions it calls linked first: it may be needed while
        // signatures are declared.)
        if self.typeof_pending.len() == 1 {
            self.link_modules(false);
        }
        let before = self.diags.len();
        let mut ctx = FnCtx::new(RetMode::Known(Ty::Void), true, self.globals.len());
        let mut ty = None;
        self.probe(&mut ctx, None, |this, ctx| {
            this.keep_literals = kind == ast::LetKind::Const;
            ty = Some(this.check_expr(ctx, init, None).ty);
        });
        // (Not known when its initializer has errors here: a part of its
        // type may be missing.)
        let failed = self.has_errors_since(before);
        self.diags.truncate(before);
        self.typeof_pending.remove(&id);
        let ty = ty.filter(|t| *t != Ty::Error && !failed)?;
        self.on_demand_types.insert(id, ty);
        Some(ty)
    }

    fn lookup(&self, ctx: &FnCtx, name: &str) -> Option<Binding> {
        for scope in ctx.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(*b);
            }
        }
        if self.is_class_capture(ctx, name) {
            return None;
        }
        self.module_get(name)
    }

    fn check_block(&mut self, ctx: &mut FnCtx, stmts: &[ast::Stmt]) -> Vec<hir::Stmt> {
        ctx.scopes.push(HashMap::default());
        let mut out = Vec::new();
        self.check_stmts(ctx, stmts, &mut out);
        ctx.scopes.pop();
        out
    }

    /// Checks a statement used as the body of `if` / loops.
    fn check_body(&mut self, ctx: &mut FnCtx, stmt: &ast::Stmt) -> Vec<hir::Stmt> {
        match &stmt.kind {
            ast::StmtKind::Block(b) => self.check_block(ctx, &b.stmts),
            _ => self.check_block(ctx, std::slice::from_ref(stmt)),
        }
    }

    pub(crate) fn check_stmt(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        out: &mut Vec<hir::Stmt>,
    ) {
        let labels = std::mem::take(&mut ctx.pending_labels);
        // A loop body may run after code later in the loop; a `catch` or
        // `finally` after any part of the `try`.
        if matches!(
            stmt.kind,
            ast::StmtKind::While { .. }
                | ast::StmtKind::DoWhile { .. }
                | ast::StmtKind::For { .. }
                | ast::StmtKind::ForOf { .. }
                | ast::StmtKind::ForIn { .. }
                | ast::StmtKind::Try { .. }
        ) {
            ctx.effects += 1;
        }
        match &stmt.kind {
            ast::StmtKind::Let {
                kind,
                name,
                ty,
                init,
            } => {
                self.check_let_stmt(ctx, stmt, kind, name, ty, init, out);
            }
            ast::StmtKind::Using {
                name,
                ty,
                init,
                is_async,
            } => {
                self.check_using_chain(
                    ctx,
                    name,
                    ty.as_ref(),
                    init,
                    *is_async,
                    stmt.span,
                    &[],
                    out,
                );
            }
            ast::StmtKind::Expr(ast::Expr {
                kind: ast::ExprKind::Call { callee, args, .. },
                span,
            }) if matches!(callee.kind, ast::ExprKind::Super) => {
                self.super_call(ctx, args, *span, out);
            }
            ast::StmtKind::Expr(e) => {
                let checked = self.check_expr(ctx, e, None);
                out.push(hir::Stmt::Expr(checked));
                if let ast::ExprKind::Call {
                    callee,
                    type_args,
                    args,
                    ..
                } = &e.kind
                {
                    self.apply_assertion_call(ctx, callee, type_args, args, e.span);
                }
            }
            ast::StmtKind::Return(value) => self.check_return(ctx, value.as_ref(), stmt.span, out),
            ast::StmtKind::If {
                cond: c,
                then,
                else_,
            } => {
                self.check_if(ctx, c, then, else_.as_deref(), out);
            }
            ast::StmtKind::While { cond: c, body } => {
                self.check_while(ctx, stmt, c, body, labels, out);
            }
            ast::StmtKind::DoWhile { body, cond } => {
                self.forget_assigned(ctx, std::slice::from_ref(stmt));
                let label = self.push_loop(ctx, labels);
                let body = self.check_body(ctx, body);
                ctx.labels.retain(|l| l.id != label);
                let cond = self.check_cond(ctx, cond);
                out.push(hir::Stmt::Loop {
                    label,
                    pre_cond: None,
                    body,
                    update: None,
                    post_cond: Some(cond),
                });
            }
            ast::StmtKind::For {
                init,
                cond,
                update,
                body,
            } => {
                self.check_for(ctx, stmt, init, cond, update, body, labels, out);
            }
            ast::StmtKind::LetPattern {
                kind,
                pattern,
                ty,
                init,
            } => self.check_let_pattern(ctx, *kind, pattern, ty.as_ref(), init, out),
            ast::StmtKind::LocalClass {
                name, qualified, ..
            } => {
                if let Some(b) = self.module_scope.get(qualified).copied() {
                    self.local_types.push((name.name.clone(), b));
                    if let Binding::Class(c) = b {
                        self.bind_class_captures(ctx, c);
                    }
                }
            }
            ast::StmtKind::LocalGenericFn { name, qualified } => {
                if let Some(b) = self.module_scope.get(qualified).copied() {
                    self.declare_local(ctx, name, b);
                }
            }
            ast::StmtKind::LocalType { name, qualified } => {
                if let Some(b) = self.module_scope.get(qualified).copied() {
                    self.local_types.push((name.name.clone(), b));
                }
            }
            ast::StmtKind::Switch { disc, cases } => {
                self.check_switch(ctx, disc, cases, labels, stmt.span, out);
            }
            ast::StmtKind::ForIn {
                kind,
                name,
                object,
                body,
            } => {
                self.check_for_in(ctx, stmt, kind, name, object, body, labels, out);
            }
            ast::StmtKind::Break(label) => match self.find_label(ctx, label.as_ref(), false) {
                Some(id) => out.push(hir::Stmt::Break(id)),
                None => self.bad_jump(label.as_ref(), "break", stmt.span),
            },
            ast::StmtKind::Continue(label) => match self.find_label(ctx, label.as_ref(), true) {
                Some(id) => out.push(hir::Stmt::Continue(id)),
                None => self.bad_jump(label.as_ref(), "continue", stmt.span),
            },
            ast::StmtKind::Block(b) => {
                let stmts = self.check_block(ctx, &b.stmts);
                out.push(hir::Stmt::Block(stmts));
            }
            ast::StmtKind::Labeled { label, body } => {
                self.check_labeled(ctx, label, body, labels, out);
            }
            ast::StmtKind::ForOf {
                kind,
                name,
                iterable,
                body,
                is_await,
            } => {
                self.check_for_of(
                    ctx, stmt, kind, name, iterable, body, *is_await, labels, out,
                );
            }
            ast::StmtKind::Function(f) => self.check_nested_fn(ctx, f, out),
            ast::StmtKind::Throw(e) => {
                let x = self.check_expr(ctx, e, None);
                let is_error = match (self.error_class(), self.class_index(x.ty)) {
                    (Some(err), Some(c)) => self.is_subclass(c, err),
                    _ => x.ty == Ty::Error,
                };
                if is_error {
                    out.push(hir::Stmt::Throw(x));
                } else if let (Ty::Never, Some(err)) = (x.ty, self.error_class()) {
                    // (A value narrowed to nothing, `if (!(e instanceof
                    // Error)) throw e;`: unreachable, thrown as an error.)
                    let t = self.classes[err].ty;
                    let x = self.coerce(x, t);
                    out.push(hir::Stmt::Throw(x));
                } else {
                    // Only errors can be thrown (design doc 11.14).
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("only `Error` values can be thrown, not `{}`", x.ty),
                        e.span,
                    );
                }
            }
            ast::StmtKind::Try {
                body,
                catch,
                finally,
            } => {
                self.check_try(ctx, stmt, body, catch, finally, out);
            }
            ast::StmtKind::Empty => {}
        }
    }

    /// Checks `let` / `const` / `var name: T = init`.
    #[allow(clippy::too_many_arguments)]
    fn check_let_stmt(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        ty: &Option<ast::TypeExpr>,
        init: &Option<ast::Expr>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let mut declared = ty.as_ref().map(|t| self.resolve_type_in(ctx, t));
        let evolving = evolve::evolving_decl(stmt);
        if let Some(at) = evolving {
            declared = self.evolving_type(ctx, at, init.is_none());
        }
        // A second `var` of the same name assigns.
        if *kind == ast::LetKind::Var {
            let existing = ctx.scopes[ctx.var_scope].get(&name.name).copied();
            if let Some(Binding::Local { id, .. }) = existing {
                if ctx.var_locals.contains(&id) {
                    if let Some(init) = init {
                        let t = ctx.locals[id.0 as usize].ty;
                        let value = self.check_expr_coerce(ctx, init, t);
                        self.forget_local(ctx, id);
                        ctx.narrow.remove(&narrow::NKey::Unassigned(id));
                        out.push(hir::Stmt::Expr(hir::Expr {
                            kind: ExprKind::Assign {
                                place: hir::Place::Local(id),
                                value: Box::new(value),
                            },
                            ty: t,
                            span: stmt.span,
                        }));
                    }
                    return;
                }
            }
        }
        let Some(init) = init else {
            // `let x: T;`: may not be read until assigned.
            let Some(t) = declared else {
                self.needs_type_or_value(name);
                return;
            };
            // (`let x!: T;`: `undefined` until assigned, read as `T`, as in
            // TypeScript.)
            let definite = matches!(ty, Some(ast::TypeExpr::Generic { name: d, .. })
                if d.name == ast::DEFINITE_TYPE);
            let local = ctx.add_local(&name.name, t);
            if let (Some(at), true) = (evolving, ctx.probing) {
                ctx.evolving.push((evolve::Slot::Local(local), at));
            }
            // (A type with `undefined` starts as `undefined`, as in
            // TypeScript: `let x: string | undefined; x ?? d`.)
            if !t.has_member(Ty::Undefined) && !definite {
                ctx.narrow
                    .insert(narrow::NKey::Unassigned(local), Ty::Never);
            }
            self.declare_let(ctx, *kind, name, local);
            out.push(hir::Stmt::Let {
                local,
                init: self.missing_value(t, name.span),
            });
            return;
        };
        // A closure in the initializer refers to the variable
        // (`const t = setInterval(() => clearInterval(t))`): it is
        // declared (boxed) first, then assigned.
        if closure::refers_in_closure(&name.name, init) {
            if let Some(t) = declared.or_else(|| self.self_referring_type(ctx, name, init)) {
                let local = ctx.add_local(&name.name, t);
                self.declare_let(ctx, *kind, name, local);
                out.push(hir::Stmt::Let {
                    local,
                    init: self.missing_value(t, name.span),
                });
                let value = self.check_expr_coerce(ctx, init, t);
                out.push(hir::Stmt::Expr(hir::Expr {
                    kind: ExprKind::Assign {
                        place: hir::Place::Local(local),
                        value: Box::new(value),
                    },
                    ty: t,
                    span: stmt.span,
                }));
                return;
            }
        }
        // An object literal constant created in the layout of the interface
        // it is used as (see `literal_layouts`).
        let literal = (*kind == ast::LetKind::Const && ty.is_none())
            .then(|| object_literal_init(init))
            .flatten();
        let mut init = init;
        if let (Some(lit), None) = (literal, declared) {
            if let Some(t) = self.layout_hint(stmt.span) {
                declared = Some(t);
                init = lit;
            }
        }
        let mut init_ty = None;
        let value = match declared {
            Some(t) => {
                let e = self.check_expr_for(ctx, init, t);
                init_ty = Some(e.ty);
                self.coerce_value(ctx, e, t)
            }
            None => {
                // (Not for temporaries, e.g. of destructuring.)
                self.keep_literals = *kind == ast::LetKind::Const && !name.name.starts_with('#');
                let e = self.check_expr(ctx, init, None);
                self.check_storable(&e, name.span);
                e
            }
        };
        let local = ctx.add_local(&name.name, value.ty);
        if let Some(lit) = literal {
            ctx.literal_locals.insert(local, stmt.span);
            self.note_literal_spreads(stmt.span, Some(lit));
        }
        if let (Some(at), true) = (evolving, ctx.probing) {
            ctx.evolving.push((evolve::Slot::Local(local), at));
        }
        if let Some(it) = init_ty.filter(|_| !ctx.closure_assigned.contains(&name.name)) {
            // `let x: T | null = new T()` narrows `x` to `T` (unless closures
            // assign it: it may have changed by any call).
            if let Some(n) = self.declared_narrowing(it, value.ty) {
                ctx.narrow.insert(narrow::NKey::Local(local), n);
            }
        }
        if *kind == ast::LetKind::Const {
            if let Some(c) = self.const_of(ctx, init) {
                ctx.const_locals.insert(local, c);
            }
            if matches!(
                init.kind,
                ast::ExprKind::Logical { .. }
                    | ast::ExprKind::Binary { .. }
                    | ast::ExprKind::Unary {
                        op: ast::UnaryOp::Not,
                        ..
                    }
                    | ast::ExprKind::InstanceOf { .. }
            ) {
                ctx.cond_aliases.insert(local, init.clone());
            }
            if let ast::ExprKind::Lambda(lam) = &init.kind {
                if let Some(pred) = self.resolve_predicate(&lam.params, lam.ret.as_ref()) {
                    ctx.local_predicates.insert(local, pred);
                }
            }
        }
        self.declare_let(ctx, *kind, name, local);
        out.push(hir::Stmt::Let { local, init: value });
    }

    /// The interface type an object literal constant's statement `span` is
    /// to be created as (see `literal_layouts`).
    fn layout_hint(&mut self, span: Span) -> Option<Ty> {
        let name = self.layout_hints.get(&span)?.clone();
        self.resolve_layout_name(&name)
    }

    /// An interface by its qualified name (`#m1.OpenOptions`).
    fn resolve_layout_name(&mut self, name: &str) -> Option<Ty> {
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
                if let Some(p) = n.strip_prefix("get#").filter(|_| ps.is_empty()) {
                    fields.push((p.to_string(), given(p, *r)));
                } else if !n.starts_with("set#") {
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
                                .filter(|x| x.0.starts_with("get#"))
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
    fn note_literal_spreads(&mut self, span: Span, init: Option<&ast::Expr>) {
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
                let getter = accessor::getter(n);
                !want.fields.iter().any(|f| f.0 == *n)
                    && !want.methods.iter().any(|m| m.0 == getter)
            })
            .map(|(n, t)| (n, t.widened()))
            .collect();
        (!extra.is_empty() && extra.iter().all(|(_, t)| simple(*t))).then(|| Ty::object(extra))
    }

    /// Checks `if (c) then else else_`, merging the narrowing of both branches.
    fn check_if(
        &mut self,
        ctx: &mut FnCtx,
        c: &ast::Expr,
        then: &ast::Stmt,
        else_: Option<&ast::Stmt>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        // `if (__isType<U>(x))` (a constant in each instance of a generic
        // body): only the branch taken is checked, as each instance's other
        // branch may not type-check (`v.value` of an untyped `Promise`).
        let is_type_call = matches!(&c.kind, ast::ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ast::ExprKind::Ident(id) if id.name == "__isType"));
        let known = match &cond.kind {
            hir::ExprKind::Seq { value, .. } if is_type_call => match value.kind {
                hir::ExprKind::Const(hir::Const::Bool(b)) => Some(b),
                _ => None,
            },
            _ => None,
        };
        if let Some(b) = known {
            let taken = if b { Some(then) } else { else_ };
            let body = match taken {
                Some(s) => self.check_body(ctx, s),
                None => Vec::new(),
            };
            // (Inline: the branch's locals are resolved already.)
            out.push(hir::Stmt::Expr(cond));
            out.extend(body);
            return;
        }
        let saved = ctx.narrow.clone();
        self.apply_facts(ctx, &t);
        let then = self.check_body(ctx, then);
        let then_state = (!leaves(&then)).then(|| ctx.narrow.clone());
        ctx.narrow = saved;
        self.apply_facts(ctx, &f);
        let else_ = match else_ {
            Some(e) => self.check_body(ctx, e),
            None => Vec::new(),
        };
        let else_state = (!leaves(&else_)).then(|| ctx.narrow.clone());
        ctx.narrow = Self::merge_states(then_state, else_state);
        // (A class and its subclasses merged: the class, as in tsc, where
        // `if (o instanceof Sub) { ... }` leaves `o` a `Base`.)
        for t in ctx.narrow.values_mut() {
            let members = t.members();
            if members.len() < 2 || members.iter().any(|m| self.class_index(*m).is_none()) {
                continue;
            }
            let kept: Vec<Ty> = members
                .iter()
                .copied()
                .filter(|m| !members.iter().any(|o| o != m && self.upcasts_to(*m, *o)))
                .collect();
            if kept.len() < members.len() {
                *t = Ty::union(kept);
            }
        }
        out.push(hir::Stmt::If { cond, then, else_ });
    }

    /// Checks `while (c) body`.
    fn check_while(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        c: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let (t, f) = self.cond_facts(ctx, c);
        let cond = self.check_cond(ctx, c);
        let entry = ctx.narrow.clone();
        self.apply_facts(ctx, &t);
        let label = self.push_loop(ctx, labels);
        let body_ast = body;
        let body = self.check_body(ctx, body);
        ctx.labels.retain(|l| l.id != label);
        ctx.narrow = entry;
        if !contains_break(body_ast) {
            self.apply_facts(ctx, &f);
        }
        out.push(hir::Stmt::Loop {
            label,
            pre_cond: Some(cond),
            body,
            update: None,
            post_cond: None,
        });
    }

    /// Checks `for (init; cond; update) body`, giving each iteration its own
    /// copy of boxed loop variables.
    #[allow(clippy::too_many_arguments)]
    fn check_for(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        init: &Option<Box<ast::Stmt>>,
        cond: &Option<ast::Expr>,
        update: &Option<ast::Expr>,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        ctx.scopes.push(HashMap::default());
        let mut stmts = Vec::new();
        match init.as_deref() {
            // Several declarations (`let i = 0, j = 1`).
            Some(ast::Stmt {
                kind: ast::StmtKind::Block(b),
                ..
            }) => {
                for s in &b.stmts {
                    self.check_stmt(ctx, s, &mut stmts);
                }
            }
            Some(init) => self.check_stmt(ctx, init, &mut stmts),
            None => {}
        }
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let facts = cond.as_ref().map(|c| self.cond_facts(ctx, c));
        let cond = cond.as_ref().map(|c| self.check_cond(ctx, c));
        let entry = ctx.narrow.clone();
        // (After the body: the condition held, for what the body does not
        // assign.)
        if let Some((t, _)) = &facts {
            self.apply_facts(ctx, t);
            self.forget_assigned(ctx, std::slice::from_ref(body));
        }
        let update = update.as_ref().map(|u| self.check_expr(ctx, u, None));
        ctx.narrow = entry.clone();
        if let Some((t, _)) = &facts {
            self.apply_facts(ctx, t);
        }
        // `let` variables of the loop captured by closures (boxed):
        // each iteration has its own, as in JavaScript. Declaring
        // a boxed local again makes a new box, so `let i = i;` runs
        // before the update (after the body and on `continue`).
        let rebox: Vec<hir::Stmt> = stmts
            .iter()
            .filter_map(|s| match s {
                hir::Stmt::Let { local, .. } if ctx.locals[local.0 as usize].boxed => {
                    let ty = ctx.locals[local.0 as usize].ty;
                    Some(hir::Stmt::Let {
                        local: *local,
                        init: hir::Expr {
                            kind: ExprKind::Load(hir::Place::Local(*local)),
                            ty,
                            span: stmt.span,
                        },
                    })
                }
                _ => None,
            })
            .collect();
        let update = if rebox.is_empty() {
            update
        } else {
            let value = update.unwrap_or(hir::Expr {
                kind: ExprKind::Const(hir::Const::Bool(false)),
                ty: Ty::Bool,
                span: stmt.span,
            });
            Some(hir::Expr {
                ty: value.ty,
                span: value.span,
                kind: ExprKind::Seq {
                    stmts: rebox,
                    value: Box::new(value),
                },
            })
        };
        let label = self.push_loop(ctx, labels);
        let body_ast = body;
        let body = self.check_body(ctx, body);
        ctx.labels.retain(|l| l.id != label);
        ctx.scopes.pop();
        ctx.narrow = entry;
        if let Some((_, f)) = &facts {
            if !contains_break(body_ast) {
                self.apply_facts(ctx, f);
            }
        }
        stmts.push(hir::Stmt::Loop {
            label,
            pre_cond: cond,
            body,
            update,
            post_cond: None,
        });
        out.push(hir::Stmt::Block(stmts));
    }

    /// Checks `for (kind name in object) body`: unrolled over the known
    /// fields, or desugared to a `for...of` over the keys.
    #[allow(clippy::too_many_arguments)]
    fn check_for_in(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        object: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        // Iterates over the keys: those of a dictionary, or the
        // field names of an object (known statically).
        let (t, _) = self.speculate(|c| c.check_expr(ctx, object, None).ty);
        let span = object.span;
        let e = |kind| ast::Expr { kind, span };
        let keys: Option<Vec<String>> = if t.dict_value().is_some() || t == Ty::Error {
            None
        } else if let Some(c) = self.class_index(t) {
            // (With an object literal's properties with getters, its
            // `get#x#fn` fields, as in JS.)
            let fields = &self.classes[c].fields;
            let accessor = |n: &str| -> Option<String> {
                let p = n.strip_suffix("#fn")?.strip_prefix("get#")?;
                Some(p.to_string())
            };
            Some(
                fields
                    .iter()
                    .filter_map(|f| {
                        if hidden_field(&f.name) {
                            accessor(&f.name)
                        } else {
                            Some(f.name.clone())
                        }
                    })
                    .collect(),
            )
        } else {
            // In source order for object literals (`fields_of`).
            self.fields_of(t)
                .map(|fs| fs.into_iter().map(|f| f.0).collect())
        };
        // `for (const k in o)` over an object variable with known
        // fields: the body once per field, with `k` a literal key,
        // so `o[k]` is a field access (as `O[Extract<keyof O,
        // string>]` in tsc).
        if let (Some(keys), ast::LetKind::Const, ast::ExprKind::Ident(_)) =
            (&keys, kind, &object.kind)
        {
            if labels.is_empty() && !contains_jump(body) {
                let mut stmts = Vec::new();
                for k in keys {
                    ctx.scopes.push(HashMap::default());
                    let bind = ast::Stmt {
                        kind: ast::StmtKind::Let {
                            kind: ast::LetKind::Const,
                            name: name.clone(),
                            ty: None,
                            init: Some(e(ast::ExprKind::Str(k.clone()))),
                        },
                        span: name.span,
                    };
                    self.check_stmt(ctx, &bind, &mut stmts);
                    self.check_stmt(ctx, body, &mut stmts);
                    ctx.scopes.pop();
                }
                out.push(hir::Stmt::Block(stmts));
                return;
            }
        }
        let iterable = match keys {
            Some(keys) => e(ast::ExprKind::Comma(vec![
                object.clone(),
                e(ast::ExprKind::Array(
                    keys.into_iter().map(|k| e(ast::ExprKind::Str(k))).collect(),
                )),
            ])),
            None if t.elem().is_some() => {
                let elem = t.elem().unwrap();
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = self.call_prelude_static_hir(
                    prelude::PreludeClass::Array,
                    "keys",
                    &[elem],
                    vec![obj_hir],
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            None if t.dict_value().is_some() => {
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = crate::expr::mk(
                    ExprKind::DictKeys(Box::new(obj_hir)),
                    Ty::array(Ty::Str),
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            // Over an `any` value: its own enumerable keys at run time
            // (`reflect.fieldNames`), as tsc / node do for any object.
            None if matches!(t, Ty::Any) => {
                let obj_hir = self.check_expr(ctx, object, None);
                let keys_hir = crate::expr::mk(
                    ExprKind::Intrinsic {
                        op: hir::Intrinsic::AnyKeys,
                        args: vec![obj_hir],
                    },
                    Ty::array(Ty::Str),
                    span,
                );
                self.bind_temp(ctx, keys_hir, out)
            }
            None => {
                // Over a union of object types: over the member it is
                // (`if (o.tag === "path") for (k in o) ... else ...`), see
                // `member_split`.
                if labels.is_empty() {
                    if let Some(split) = self.member_split(ctx, object) {
                        let for_in = ast::Stmt {
                            kind: ast::StmtKind::ForIn {
                                kind: *kind,
                                name: name.clone(),
                                object: object.clone(),
                                body: Box::new(body.clone()),
                            },
                            span: stmt.span,
                        };
                        let saved = ctx.narrow.clone();
                        let mut parts = Vec::new();
                        for (test, facts) in split {
                            self.apply_facts(ctx, &facts);
                            let mut stmts = Vec::new();
                            self.check_stmt(ctx, &for_in, &mut stmts);
                            ctx.narrow = saved.clone();
                            parts.push((test, stmts));
                        }
                        let (_, last) = parts.pop().expect("members");
                        let chain = parts.into_iter().rev().fold(last, |else_, (test, then)| {
                            vec![hir::Stmt::If {
                                cond: test.expect("a member's test"),
                                then,
                                else_,
                            }]
                        });
                        out.push(hir::Stmt::Block(chain));
                        return;
                    }
                }
                if t != Ty::Error {
                    self.error(
                        codes::NOT_IMPLEMENTED,
                        format!("`for...in` over `{t}` is not implemented yet"),
                        span,
                    );
                }
                return;
            }
        };
        let dict_local = match (&object.kind, t.dict_value()) {
            (ast::ExprKind::Ident(id), Some(_)) => match self.lookup(ctx, &id.name) {
                Some(Binding::Local { id, .. }) => Some(hir::Place::Local(id)),
                Some(Binding::Global { id, .. }) => Some(hir::Place::Global(id)),
                _ => None,
            },
            _ => None,
        };
        if let Some(d) = &dict_local {
            ctx.dict_keys.push((d.clone(), name.name.clone()));
        }
        ctx.pending_labels = labels;
        let desugared = ast::Stmt {
            kind: ast::StmtKind::ForOf {
                kind: *kind,
                name: name.clone(),
                iterable,
                body: Box::new(body.clone()),
                is_await: false,
            },
            span: stmt.span,
        };
        self.check_stmt(ctx, &desugared, out);
        if dict_local.is_some() {
            ctx.dict_keys.pop();
        }
    }

    /// Checks `label: body` (a labeled loop or a labeled block).
    fn check_labeled(
        &mut self,
        ctx: &mut FnCtx,
        label: &ast::Ident,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let is_loop = matches!(
            body.kind,
            ast::StmtKind::While { .. }
                | ast::StmtKind::DoWhile { .. }
                | ast::StmtKind::For { .. }
                | ast::StmtKind::ForOf { .. }
                | ast::StmtKind::Labeled { .. }
        );
        if is_loop {
            let mut labels = labels;
            labels.push(label.name.clone());
            ctx.pending_labels = labels;
            self.check_stmt(ctx, body, out);
        } else {
            let id = self.new_label();
            ctx.labels.push(Label {
                name: Some(label.name.clone()),
                id,
                is_loop: false,
                is_switch: false,
            });
            let body = self.check_body(ctx, body);
            ctx.labels.pop();
            out.push(hir::Stmt::Labeled { label: id, body });
        }
    }

    /// Checks `for [await] (kind name of iterable) body`.
    #[allow(clippy::too_many_arguments)]
    fn check_for_of(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        iterable: &ast::Expr,
        body: &ast::Stmt,
        is_await: bool,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        if is_await {
            self.check_for_await(ctx, stmt, kind, name, iterable, body, labels, out);
            return;
        }
        if let (ast::ExprKind::Ident(x), Some((rest, n))) = (&iterable.kind, &ctx.rest_spec) {
            if x.name == *rest {
                let n = *n;
                let lowered = self.unroll_rest_loop(n, *kind, name, body, &labels, stmt.span);
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        let it = self.check_expr(ctx, iterable, None);
        let it = self.template_strings_as_array(it);
        let it = self.tuple_as_array(ctx, it);
        let it = self.union_arrays_as_array(it);
        // A class or interface with `[Symbol.iterator]()`: iterate
        // over what it returns.
        {
            if self.has_method(it.ty, "@@iterator") && self.generator_elem(it.ty).is_none() {
                let span = stmt.span;
                let tmp = self.bind_temp(ctx, it, out);
                let call = ast::Expr {
                    kind: ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(ast::Expr {
                            kind: ast::ExprKind::Member {
                                object: Box::new(tmp),
                                property: ast::Ident {
                                    name: "@@iterator".into(),
                                    span,
                                },
                                optional: false,
                            },
                            span,
                        }),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                };
                let iter = self.check_expr(ctx, &call, None);
                let gen = self.generator_elem(iter.ty).is_some();
                let iter = self.bind_temp(ctx, iter, out);
                let lowered = self.iterate(iter, gen, *kind, name, body, span);
                ctx.pending_labels = labels;
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        // An iterator with `next()` (not a generator).
        if self.generator_elem(it.ty).is_none()
            && it.ty.elem().is_none()
            && it.ty != Ty::Str
            && self
                .class_index(it.ty)
                .is_some_and(|c| self.classes[c].method("next").is_some())
        {
            let span = stmt.span;
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate(iter, false, *kind, name, body, span);
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        // A generator: `while (#it.advance()) { const x = #it.value;
        // ... }`
        if self.generator_elem(it.ty).is_some() {
            self.check_for_of_generator(ctx, stmt, it, kind, name, body, labels, out);
            return;
        }
        // `any`: its elements (a string's characters or an array's
        // elements, found at run time) as `any` values.
        let it = match it.ty {
            Ty::Any => {
                let span = it.span;
                self.perf(
                    codes::PERF_ANY_ACCESS,
                    "`for...of` over an `any` value".into(),
                    span,
                    "give the value a type",
                );
                self.call_prelude_fn_hir(crate::prelude::PreludeFn::AnyElems, &[], vec![it], span)
            }
            _ => it,
        };
        // `never` (unreachable code): no elements.
        let it = if it.ty == Ty::Never {
            let span = it.span;
            crate::expr::mk(
                ExprKind::Seq {
                    stmts: vec![hir::Stmt::Expr(it)],
                    value: Box::new(crate::expr::mk(
                        ExprKind::ArrayLit(Vec::new()),
                        Ty::array(Ty::Never),
                        span,
                    )),
                },
                Ty::array(Ty::Never),
                span,
            )
        } else {
            it
        };
        let elem_ty = match it.ty {
            Ty::Error => Ty::Error,
            Ty::Str => Ty::Str,
            t => match t.elem() {
                Some(e) => e,
                None => {
                    self.error(
                        codes::NOT_ITERABLE,
                        format!("a value of type `{t}` cannot be iterated with `for...of`"),
                        iterable.span,
                    );
                    Ty::Error
                }
            },
        };
        out.push(self.for_of(ctx, labels, *kind, name, it, elem_ty, body, stmt.span));
    }

    /// Checks `for await (kind name of iterable) body`: over an async
    /// iterable, an async iterator, or a sync iterable whose elements are
    /// awaited.
    #[allow(clippy::too_many_arguments)]
    fn check_for_await(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        kind: &ast::LetKind,
        name: &ast::Ident,
        iterable: &ast::Expr,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        if !ctx
            .resumable
            .is_some_and(|r| matches!(r.mode, generator::Mode::Async | generator::Mode::AsyncGen))
        {
            self.error(
                codes::NOT_IMPLEMENTED,
                "`for await` is only allowed in `async` functions and at the top \
                             level (not in nested functions)",
                stmt.span,
            );
            return;
        }
        let span = stmt.span;
        let it = self.check_expr(ctx, iterable, None);
        let it = self.tuple_as_array(ctx, it);
        if it.ty == Ty::Error {
            return;
        }
        // A class or interface with `[Symbol.asyncIterator]()`
        // (other than `AsyncGenerator`, which is already an async
        // iterator).
        {
            if self.has_method(it.ty, "@@asyncIterator")
                && self.async_generator_args(it.ty).is_none()
            {
                let tmp = self.bind_temp(ctx, it, out);
                let call = ast::Expr {
                    kind: ast::ExprKind::Call {
                        optional: false,
                        callee: Box::new(ast::Expr {
                            kind: ast::ExprKind::Member {
                                object: Box::new(tmp),
                                property: ast::Ident {
                                    name: "@@asyncIterator".into(),
                                    span,
                                },
                                optional: false,
                            },
                            span,
                        }),
                        type_args: Vec::new(),
                        args: Vec::new(),
                    },
                    span,
                };
                let iter = self.check_expr(ctx, &call, None);
                let iter = self.bind_temp(ctx, iter, out);
                let lowered = self.iterate_next(iter, true, *kind, name, body, span);
                ctx.pending_labels = labels;
                self.check_stmt(ctx, &lowered, out);
                return;
            }
        }
        // `AsyncGenerator` or an async iterator with `next():
        // Promise<IteratorResult<...>>`.
        if self.async_iterator_elem(it.ty, iterable.span).is_some() {
            let iter = self.bind_temp(ctx, it, out);
            let lowered = self.iterate_next(iter, true, *kind, name, body, span);
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        // Sync iterable: `for (const #raw of xs) { const name =
        // await #raw; body }`.
        if self.iter_elem(it.ty, iterable.span).is_some() {
            let tmp = self.bind_temp(ctx, it, out);
            self.temps += 1;
            let raw = ast::Ident {
                name: format!("#aw_el{}", self.temps),
                span,
            };
            let bind = ast::Stmt {
                kind: ast::StmtKind::Let {
                    kind: *kind,
                    name: name.clone(),
                    ty: None,
                    init: Some(ast::Expr {
                        kind: ast::ExprKind::Await(Box::new(ast::Expr {
                            kind: ast::ExprKind::Ident(raw.clone()),
                            span,
                        })),
                        span,
                    }),
                },
                span,
            };
            let lowered = ast::Stmt {
                kind: ast::StmtKind::ForOf {
                    kind: ast::LetKind::Const,
                    name: raw,
                    iterable: tmp,
                    body: Box::new(ast::Stmt {
                        kind: ast::StmtKind::Block(ast::Block {
                            stmts: vec![bind, body.clone()].into(),
                            span,
                        }),
                        span,
                    }),
                    is_await: false,
                },
                span,
            };
            ctx.pending_labels = labels;
            self.check_stmt(ctx, &lowered, out);
            return;
        }
        self.error(
            codes::NOT_ITERABLE,
            format!(
                "a value of type `{}` cannot be iterated with `for await...of`",
                it.ty
            ),
            iterable.span,
        );
    }

    /// Checks `for...of` over a generator `it`, lowered to `try { while
    /// (#it.advance()) { const name = #it.value; body } } finally {
    /// #it.__close() }`.
    #[allow(clippy::too_many_arguments)]
    fn check_for_of_generator(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        it: hir::Expr,
        kind: &ast::LetKind,
        name: &ast::Ident,
        body: &ast::Stmt,
        labels: Vec<String>,
        out: &mut Vec<hir::Stmt>,
    ) {
        let span = stmt.span;
        let tmp = self.bind_temp(ctx, it, out);
        let call = |m: &str| ast::Expr {
            kind: ast::ExprKind::Call {
                optional: false,
                callee: Box::new(ast::Expr {
                    kind: ast::ExprKind::Member {
                        object: Box::new(tmp.clone()),
                        property: ast::Ident {
                            name: m.to_string(),
                            span,
                        },
                        optional: false,
                    },
                    span,
                }),
                type_args: Vec::new(),
                args: Vec::new(),
            },
            span,
        };
        let value = ast::Expr {
            kind: ast::ExprKind::Member {
                object: Box::new(tmp.clone()),
                property: ast::Ident {
                    name: "value".into(),
                    span,
                },
                optional: false,
            },
            span,
        };
        let first = ast::Stmt {
            kind: ast::StmtKind::Let {
                kind: *kind,
                name: name.clone(),
                ty: None,
                init: Some(value),
            },
            span,
        };
        let mut loop_stmt = ast::Stmt {
            kind: ast::StmtKind::While {
                cond: call("advance"),
                body: Box::new(ast::Stmt {
                    kind: ast::StmtKind::Block(ast::Block {
                        stmts: vec![first, body.clone()].into(),
                        span,
                    }),
                    span,
                }),
            },
            span,
        };
        for label in labels.into_iter().rev() {
            loop_stmt = ast::Stmt {
                kind: ast::StmtKind::Labeled {
                    label: ast::Ident { name: label, span },
                    body: Box::new(loop_stmt),
                },
                span,
            };
        }
        let lowered = ast::Stmt {
            kind: ast::StmtKind::Try {
                body: ast::Block {
                    stmts: vec![loop_stmt].into(),
                    span,
                },
                catch: None,
                finally: Some(ast::Block {
                    stmts: vec![ast::Stmt {
                        kind: ast::StmtKind::Expr(call("__close")),
                        span,
                    }]
                    .into(),
                    span,
                }),
            },
            span,
        };
        self.check_stmt(ctx, &lowered, out);
    }

    /// Checks `try body catch finally`.
    fn check_try(
        &mut self,
        ctx: &mut FnCtx,
        stmt: &ast::Stmt,
        body: &ast::Block,
        catch: &Option<ast::CatchClause>,
        finally: &Option<ast::Block>,
        out: &mut Vec<hir::Stmt>,
    ) {
        self.forget_assigned(ctx, std::slice::from_ref(stmt));
        let entry = ctx.narrow.clone();
        let body = self.check_block(ctx, &body.stmts);
        let body_state = (!leaves(&body)).then(|| ctx.narrow.clone());
        ctx.narrow = entry.clone();
        let catch = catch
            .as_ref()
            .map(|ast::CatchClause { param, body: block }| {
                ctx.scopes.push(HashMap::default());
                let local = param.as_ref().map(|(name, ty)| {
                    let err_ty = self
                        .error_class()
                        .map(|c| self.classes[c].ty)
                        .unwrap_or(Ty::Error);
                    if let Some(t) = ty {
                        let declared = self.resolve_type(t);
                        if declared != err_ty && declared != Ty::Error {
                            self.error(
                                codes::TYPE_MISMATCH,
                                "a catch variable has type `Error`",
                                t.span(),
                            );
                        }
                    }
                    let local = ctx.add_local(&name.name, err_ty);
                    self.declare_local(
                        ctx,
                        name,
                        Binding::Local {
                            id: local,
                            mutable: true,
                        },
                    );
                    local
                });
                let stmts = self.check_block(ctx, &block.stmts);
                ctx.scopes.pop();
                (local, stmts)
            });
        let catch_state = match &catch {
            Some((_, stmts)) => (!leaves(stmts)).then(|| ctx.narrow.clone()),
            None => None,
        };
        // Variables assigned on every way out of the statement: by the body
        // when it completes, and by the `catch` when it does (without one,
        // the statement completes only when the body does; a `finally`
        // rethrows).
        let assigned_after: Vec<narrow::NKey> = entry
            .keys()
            .filter(|k| matches!(k, narrow::NKey::Unassigned(_)))
            .filter(|k| {
                let by_body = body_state.as_ref().is_none_or(|s| !s.contains_key(*k));
                let by_catch =
                    catch.is_none() || catch_state.as_ref().is_none_or(|s| !s.contains_key(*k));
                by_body && by_catch && (body_state.is_some() || catch_state.is_some())
            })
            .cloned()
            .collect();
        // (A `catch` that always leaves: what the body established holds
        // after the statement, `try { x = f(); } catch { return; }`.)
        ctx.narrow = match (&catch, &body_state, finally) {
            (Some((_, stmts)), Some(state), None) if leaves(stmts) => state.clone(),
            _ => entry,
        };
        let finally = finally.as_ref().map(|b| self.check_block(ctx, &b.stmts));
        for k in assigned_after {
            ctx.narrow.remove(&k);
        }
        out.push(hir::Stmt::Try {
            body,
            catch,
            finally,
        });
    }

    /// Lowers `for (const x of it) body` to an index loop:
    ///
    /// ```text
    /// { let tmp = it; let i: i32 = 0;
    ///   loop (i < length(tmp); i += step) { let x = tmp[i]; body } }
    /// ```
    ///
    /// Strings step by code point.
    #[allow(clippy::too_many_arguments)]
    fn for_of(
        &mut self,
        ctx: &mut FnCtx,
        labels: Vec<String>,
        kind: ast::LetKind,
        name: &ast::Ident,
        it: hir::Expr,
        elem_ty: Ty,
        body: &ast::Stmt,
        span: Span,
    ) -> hir::Stmt {
        use hir::{CmpOp, CompoundOp, Const, ExprKind, Place};
        let mk = |kind: ExprKind, ty: Ty| hir::Expr { kind, ty, span };
        let is_str = it.ty == Ty::Str;
        let it_ty = it.ty;
        let tmp = ctx.add_local("<iterable>", it_ty);
        let idx = ctx.add_local("<index>", Ty::I32);
        let load_tmp = || mk(ExprKind::Load(Place::Local(tmp)), it_ty);
        let load_idx = || mk(ExprKind::Load(Place::Local(idx)), Ty::I32);
        let len = if is_str {
            mk(ExprKind::StrLen(Box::new(load_tmp())), Ty::I32)
        } else {
            mk(ExprKind::ArrayLen(Box::new(load_tmp())), Ty::I32)
        };
        let cond = mk(
            ExprKind::Compare {
                op: CmpOp::Lt,
                lhs: Box::new(load_idx()),
                rhs: Box::new(len),
            },
            Ty::Bool,
        );
        let element = if is_str {
            mk(
                ExprKind::StrCodePointStr {
                    string: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                },
                Ty::Str,
            )
        } else {
            crate::expr::checked_elem(mk(
                ExprKind::Load(Place::Elem {
                    array: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                }),
                elem_ty,
            ))
        };
        let step = if is_str {
            mk(
                ExprKind::StrCharLen {
                    string: Box::new(load_tmp()),
                    index: Box::new(load_idx()),
                },
                Ty::I32,
            )
        } else {
            mk(ExprKind::Const(Const::I32(1)), Ty::I32)
        };
        let update = mk(
            ExprKind::CompoundAssign {
                place: Place::Local(idx),
                op: CompoundOp::Arith(hir::BinOp::Add),
                value: Box::new(step),
            },
            Ty::I32,
        );
        let label = self.push_loop(ctx, labels);
        ctx.scopes.push(HashMap::default());
        let var = ctx.add_local(&name.name, elem_ty);
        self.declare_local(
            ctx,
            name,
            Binding::Local {
                id: var,
                mutable: kind != ast::LetKind::Const,
            },
        );
        let mut stmts = vec![hir::Stmt::Let {
            local: var,
            init: element,
        }];
        stmts.extend(self.check_body(ctx, body));
        ctx.scopes.pop();
        ctx.labels.retain(|l| l.id != label);
        hir::Stmt::Block(vec![
            hir::Stmt::Let {
                local: tmp,
                init: it,
            },
            hir::Stmt::Let {
                local: idx,
                init: mk(ExprKind::Const(Const::I32(0)), Ty::I32),
            },
            hir::Stmt::Loop {
                label,
                pre_cond: Some(cond),
                body: stmts,
                update: Some(update),
                post_cond: None,
            },
        ])
    }

    /// The built-in `Error` class.
    fn error_class(&self) -> Option<usize> {
        match self.prelude_get("Error").as_ref() {
            Some(Binding::Class(c)) => Some(*c),
            _ => None,
        }
    }

    fn error_classes(&self) -> Option<hir::ErrorClasses> {
        let class = |name: &str| match self.prelude_get(name).as_ref() {
            Some(Binding::Class(c)) => Some(hir::ClassId(*c as u32)),
            _ => None,
        };
        Some(hir::ErrorClasses {
            error: class("Error")?,
            type_error: class("TypeError")?,
            range_error: class("RangeError")?,
            syntax_error: class("SyntaxError")?,
        })
    }

    /// Drops narrowing facts about paths assigned in `stmts` (before a
    /// loop, whose body may run again after the assignments).
    fn forget_assigned(&mut self, ctx: &mut FnCtx, stmts: &[ast::Stmt]) {
        let (locals, fields) = narrow::assigned_paths(stmts);
        let mut ids = Vec::new();
        let mut globals = Vec::new();
        for name in &locals {
            match self.lookup(ctx, name) {
                Some(Binding::Local { id, .. }) => ids.push(id),
                Some(Binding::Global { id, .. }) => globals.push(id),
                _ => {}
            }
        }
        for id in ids {
            self.forget_local(ctx, id);
        }
        for g in globals {
            self.forget_global(ctx, g);
        }
        for f in &fields {
            self.forget_field(ctx, f);
        }
    }

    /// `super(args)` as a statement of a derived class constructor.
    fn super_call(
        &mut self,
        ctx: &mut FnCtx,
        args: &[ast::Expr],
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        let top_level = ctx.in_ctor && ctx.scopes.len() == ctx.ctor_body_depth;
        let parent = ctx.this_class.and_then(|c| self.classes[c].parent);
        let (Some(parent), true, Some(setup)) = (parent, top_level, ctx.pending_setup.take())
        else {
            let msg = if ctx.in_ctor && parent.is_some() && top_level {
                "`super(...)` is called more than once"
            } else {
                "`super(...)` can only be called at the top level of a derived class constructor"
            };
            self.error(codes::SUPER, msg, span);
            return;
        };
        let parent_ctor = self.classes[parent].ctor;
        let this_expr = hir::Expr {
            kind: hir::ExprKind::Load(hir::Place::Local(LocalId(0))),
            ty: self.classes[parent].ty,
            span,
        };
        if self.overloads.contains_key(&parent_ctor) {
            let call = self.overload_call_with(
                ctx,
                crate::overload::OverloadTarget::Super { this: this_expr },
                parent_ctor,
                "super",
                args,
                span,
            );
            out.push(hir::Stmt::Expr(call));
            out.extend(setup);
            return;
        }
        let params = self.funcs[parent_ctor.0 as usize].params.clone();
        let mut hargs = vec![this_expr];
        hargs.extend(self.check_args(ctx, "super", &params, args, span));
        out.push(hir::Stmt::Expr(hir::Expr {
            kind: hir::ExprKind::Call {
                func: parent_ctor,
                args: hargs,
            },
            ty: Ty::Void,
            span,
        }));
        out.extend(setup);
    }

    /// Pushes the labels of a loop: one unnamed entry plus one per label
    /// written before it. All share the same [`LabelId`].
    fn push_loop(&mut self, ctx: &mut FnCtx, names: Vec<String>) -> LabelId {
        let id = self.new_label();
        for name in names {
            ctx.labels.push(Label {
                name: Some(name),
                id,
                is_loop: true,
                is_switch: false,
            });
        }
        ctx.labels.push(Label {
            name: None,
            id,
            is_loop: true,
            is_switch: false,
        });
        id
    }

    fn find_label(
        &self,
        ctx: &FnCtx,
        name: Option<&ast::Ident>,
        continue_: bool,
    ) -> Option<LabelId> {
        ctx.labels
            .iter()
            .rev()
            .find(|l| match name {
                Some(n) => l.name.as_deref() == Some(n.name.as_str()) && (!continue_ || l.is_loop),
                None => l.name.is_none() && (l.is_loop || (l.is_switch && !continue_)),
            })
            .map(|l| l.id)
    }

    fn bad_jump(&mut self, label: Option<&ast::Ident>, what: &str, span: Span) {
        let msg = match label {
            Some(l) => format!(
                "`{what} {}` does not refer to an enclosing loop or label",
                l.name
            ),
            None => format!("`{what}` outside of a loop"),
        };
        self.error(codes::BAD_JUMP, msg, span);
    }

    /// With an inferred return type: a `return` of type `t` where `prev`
    /// was inferred so far.
    fn widen_ret(&mut self, ctx: &mut FnCtx, prev: Ty, t: Ty) {
        // (Object types with different properties: one, see
        // `normalized_objects`.)
        let new =
            typeops::normalized_objects(prev, t).unwrap_or_else(|| typeops::common_type(prev, t));
        if new != prev {
            ctx.ret = RetMode::Infer(Some(new));
            ctx.ret_widened = true;
        }
    }

    /// The return type after checking a body: `Ok` when the body is done,
    /// `Err` with the type to check it again with, when an inferred type
    /// was widened (returns of different types, or a path that returns
    /// nothing: `T | undefined`, as in TypeScript). A known type that
    /// includes `undefined` may be left without a `return`.
    fn finish_ret(
        &mut self,
        ctx: &FnCtx,
        body: &mut Vec<hir::Stmt>,
        name: &str,
        span: Span,
    ) -> Result<Ty, Ty> {
        if let (RetMode::Infer(None), Some(at)) = (&ctx.ret, ctx.ret_empty_array) {
            // Only `return []`: nothing gives its element type.
            self.diags.push(
                Diagnostic::error(
                    codes::CANNOT_INFER,
                    "cannot infer the element type of an empty array",
                )
                .with_span(at)
                .with_help("add a return type annotation"),
            );
            return Ok(Ty::Error);
        }
        let (ret, inferred) = match ctx.ret {
            RetMode::Known(t) => (t, false),
            RetMode::Infer(t) => (t.unwrap_or(Ty::Void), true),
        };
        let open = !matches!(ret, Ty::Void | Ty::Error | Ty::Never) && !terminates(body);
        if inferred && (ctx.ret_widened || open) {
            return Err(if open {
                typeops::common_type(ret, Ty::Undefined)
            } else {
                ret
            });
        }
        if open {
            if ret == Ty::Unknown || ret == Ty::Any || ret.has_member(Ty::Undefined) {
                let u = hir::Expr {
                    kind: ExprKind::Const(hir::Const::Undefined),
                    ty: Ty::Undefined,
                    span,
                };
                body.push(hir::Stmt::Return(Some(self.coerce(u, ret))));
            } else {
                self.error(
                    codes::MISSING_RETURN,
                    format!("function `{name}` must return a value of type `{ret}` on every path"),
                    span,
                );
            }
        }
        Ok(ret)
    }

    fn check_return(
        &mut self,
        ctx: &mut FnCtx,
        value: Option<&ast::Expr>,
        span: Span,
        out: &mut Vec<hir::Stmt>,
    ) {
        if ctx.is_init {
            self.error(codes::BAD_JUMP, "`return` outside of a function", span);
            return;
        }
        // A promise returned from an async function: its value (as
        // `return await p`; the function's promise follows it in JavaScript).
        let awaited;
        let value = match value {
            Some(v)
                if ctx
                    .resumable
                    .is_some_and(|r| r.mode == generator::Mode::Async)
                    && !matches!(v.kind, ast::ExprKind::Await(_))
                    && {
                        let (t, _) = self.speculate(|c| c.check_expr(ctx, v, None).ty);
                        self.promise_elem(t).is_some()
                    } =>
            {
                awaited = ast::Expr {
                    kind: ast::ExprKind::Await(Box::new(v.clone())),
                    span: v.span,
                };
                Some(&awaited)
            }
            v => v,
        };
        match (&ctx.ret, value) {
            (RetMode::Known(Ty::Void), Some(v)) => {
                let e = self.check_expr(ctx, v, None);
                // (`undefined` too, as TypeScript allows: `return void f()`.)
                // (`any` too: it is assignable to everything.)
                if !matches!(
                    e.ty,
                    Ty::Void | Ty::Undefined | Ty::Error | Ty::Never | Ty::Any
                ) && !ctx.void_from_context
                {
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!(
                            "this function returns `void`, but a `{}` is returned here",
                            e.ty
                        ),
                        v.span,
                    );
                }
                out.push(hir::Stmt::Expr(e));
                out.push(hir::Stmt::Return(None));
            }
            (RetMode::Known(t), Some(v)) => {
                let t = *t;
                let e = self.check_expr_coerce(ctx, v, t);
                out.push(hir::Stmt::Return(Some(e)));
            }
            // (`return;` gives `undefined`, which `unknown` and `any` take,
            // as in TypeScript: a callback typed `(k) => unknown`.)
            (RetMode::Known(t), None)
                if t.has_member(Ty::Undefined) || matches!(*t, Ty::Unknown | Ty::Any) =>
            {
                let t = *t;
                let u = hir::Expr {
                    kind: ExprKind::Const(hir::Const::Undefined),
                    ty: Ty::Undefined,
                    span,
                };
                out.push(hir::Stmt::Return(Some(self.coerce(u, t))));
            }
            (RetMode::Known(t), None) => {
                if !matches!(*t, Ty::Void | Ty::Error) {
                    let t = *t;
                    self.error(
                        codes::TYPE_MISMATCH,
                        format!("a value of type `{t}` must be returned"),
                        span,
                    );
                }
                out.push(hir::Stmt::Return(None));
            }
            (RetMode::Infer(prev), Some(v)) => {
                let e = match *prev {
                    Some(Ty::Void) => {
                        // `return;` before: `T | undefined`.
                        let e = self.check_expr(ctx, v, None);
                        if !matches!(e.ty, Ty::Void | Ty::Error) {
                            self.widen_ret(ctx, Ty::Undefined, e.ty);
                        }
                        e
                    }
                    Some(t) => {
                        // (An object type returned before says nothing of
                        // an object literal of other properties returned
                        // now, also as a branch of a conditional.)
                        let other = other_literal(v, t);
                        let e = if other {
                            self.check_expr(ctx, v, None)
                        } else {
                            self.check_expr_for(ctx, v, t)
                        };
                        let mark = self.diags.len();
                        let y = self.coerce(e.clone(), t);
                        // (Such a literal widens the type even when it
                        // would convert: its other properties are read.)
                        let widens = other
                            && e.ty != t
                            && typeops::normalized_objects(t, e.ty).is_some_and(|n| n != t);
                        if (self.diags.len() == mark || e.ty == Ty::Void) && !widens {
                            y
                        } else {
                            // Another type: the return type is the
                            // common type (checked again, see
                            // `finish_ret`).
                            self.diags.truncate(mark);
                            self.widen_ret(ctx, t, e.ty);
                            e
                        }
                    }
                    None if matches!(&v.kind, ast::ExprKind::Array(items) if items.is_empty()) => {
                        // `return []` first: typed by the other returns
                        // (checked again with their type, see
                        // `finish_ret`; `never[]` in TypeScript, which
                        // the other array types absorb).
                        ctx.ret_empty_array.get_or_insert(v.span);
                        ctx.ret_widened = true;
                        out.push(hir::Stmt::Return(Some(crate::expr::error_expr(v.span))));
                        return;
                    }
                    None => {
                        // (As in TypeScript, a union of literals returned is
                        // the return type: `b ? "a" : "b"`; one literal
                        // widens.)
                        self.keep_literal_unions = true;
                        let e = self.check_expr(ctx, v, None);
                        ctx.ret = RetMode::Infer(Some(e.ty));
                        e
                    }
                };
                if e.ty == Ty::Void {
                    out.push(hir::Stmt::Expr(e));
                    out.push(hir::Stmt::Return(None));
                } else {
                    out.push(hir::Stmt::Return(Some(e)));
                }
            }
            (RetMode::Infer(prev), None) => {
                match *prev {
                    None => ctx.ret = RetMode::Infer(Some(Ty::Void)),
                    Some(Ty::Void | Ty::Error) => {}
                    Some(t) => self.widen_ret(ctx, t, Ty::Undefined),
                }
                out.push(hir::Stmt::Return(None));
            }
        }
    }

    fn finish(mut self) -> hir::Program {
        prof("finish: class values", || self.prepend_class_value_inits());
        let (ifaces, itables) = prof("finish: interfaces", || self.finish_ifaces());
        let mut funcs: Vec<hir::Function> = Vec::new();
        let mut exports = Vec::new();
        let mut exported_names: HashSet<String> = HashSet::default();
        for (i, info) in self.funcs.iter_mut().enumerate() {
            // (The exports of the entry module, and the library's: another
            // module's, `#m1.name`, are for the modules importing it, not
            // for the host.)
            let of_entry = info.name == "#default" || !info.name.starts_with('#');
            if info.exported && of_entry {
                let name = if info.name == "#default" {
                    "default".to_string()
                } else {
                    info.name.clone()
                };
                if exported_names.insert(name.clone()) {
                    exports.push(hir::Export {
                        name,
                        func: FuncId(i as u32),
                    });
                }
            }
            funcs.push(info.hir.take().unwrap_or_else(|| hir::Function {
                name: info.name.clone(),
                params: Vec::new(),
                ret: Ty::Error,
                locals: Vec::new(),
                body: Vec::new(),
                span: Span::default(),
                captures: None,
            }));
        }
        // Root-level aliased / re-exported functions.
        let mut root_exports: Vec<(&String, FuncId)> = self
            .module_exports
            .iter()
            .filter_map(|((ns, name), b)| match b {
                Binding::Func(id)
                    if ns.is_empty() && self.funcs[id.0 as usize].type_params.is_empty() =>
                {
                    Some((name, *id))
                }
                _ => None,
            })
            .collect();
        root_exports.sort_by(|a, b| a.0.cmp(b.0));
        for (name, func) in root_exports {
            if exported_names.insert(name.clone()) {
                exports.push(hir::Export {
                    name: name.clone(),
                    func,
                });
            }
        }
        let init = FuncId(funcs.len() as u32);
        funcs.push(self.init.take().expect("init checked"));
        hir::Program {
            rest_methods: std::mem::take(&mut self.rest_methods),
            funcs,
            classes: self.finish_classes(),
            ifaces,
            itables,
            globals: self
                .globals
                .iter()
                .map(|g| hir::Global {
                    name: g.name.clone(),
                    ty: g.ty.unwrap_or(Ty::Error),
                })
                .collect(),
            init,
            exports,
            errors: self.error_classes(),
            types: std::mem::take(&mut self.types),
            hosts: self.hosts,
        }
    }
}

/// Whether control never falls off the end of `stmts`.
/// Whether a `switch` clause body cannot fall through to the next one.
fn ends_clause(stmts: &[hir::Stmt], label: LabelId) -> bool {
    match stmts.last() {
        Some(hir::Stmt::Break(l)) if *l == label => true,
        Some(hir::Stmt::Block(b)) => ends_clause(b, label) || terminates(stmts),
        _ => terminates(stmts),
    }
}

/// Whether control never continues after `stmts`: they terminate, or
/// jump with `break` / `continue` (for narrowing after an `if`).
fn leaves(stmts: &[hir::Stmt]) -> bool {
    terminates(stmts)
        || stmts.iter().any(|s| match s {
            hir::Stmt::Break(_) | hir::Stmt::Continue(_) => true,
            hir::Stmt::Block(b) => leaves(b),
            hir::Stmt::If { then, else_, .. } => leaves(then) && leaves(else_),
            _ => false,
        })
}

fn terminates(stmts: &[hir::Stmt]) -> bool {
    stmts.iter().any(stmt_terminates)
}

fn stmt_terminates(s: &hir::Stmt) -> bool {
    match s {
        hir::Stmt::Return(_) => true,
        hir::Stmt::Block(b) => terminates(b),
        hir::Stmt::Labeled { label, body } => terminates(body) && !breaks_to(body, *label),
        hir::Stmt::If { then, else_, .. } => terminates(then) && terminates(else_),
        hir::Stmt::Loop {
            label,
            pre_cond,
            body,
            ..
        } => {
            let infinite = match pre_cond {
                None => true,
                Some(c) => matches!(c.kind, hir::ExprKind::Const(hir::Const::Bool(true))),
            };
            infinite && !breaks_to(body, *label)
        }
        hir::Stmt::Expr(e) => e.ty == Ty::Never,
        hir::Stmt::Throw(_) | hir::Stmt::Exhausted => true,
        hir::Stmt::Try {
            body,
            catch,
            finally,
        } => {
            finally.as_ref().is_some_and(|f| terminates(f))
                || (terminates(body) && catch.as_ref().is_none_or(|(_, c)| terminates(c)))
        }
        _ => false,
    }
}

fn breaks_to(stmts: &[hir::Stmt], label: LabelId) -> bool {
    stmts.iter().any(|s| match s {
        hir::Stmt::Break(l) => *l == label,
        hir::Stmt::Block(b) | hir::Stmt::Labeled { body: b, .. } => breaks_to(b, label),
        hir::Stmt::If { then, else_, .. } => breaks_to(then, label) || breaks_to(else_, label),
        hir::Stmt::Loop { body, .. } => breaks_to(body, label),
        _ => false,
    })
}

#[cfg(test)]
mod tests;

/// Whether a statement contains a `break` or `continue` (conservatively, at
/// any depth, also in nested loops).
fn contains_jump(s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    match &s.kind {
        S::Break(_) | S::Continue(_) => true,
        S::Block(b) => b.stmts.iter().any(contains_jump),
        S::If { then, else_, .. } => {
            contains_jump(then) || else_.as_deref().is_some_and(contains_jump)
        }
        S::While { body, .. }
        | S::DoWhile { body, .. }
        | S::For { body, .. }
        | S::ForOf { body, .. }
        | S::ForIn { body, .. }
        | S::Labeled { body, .. } => contains_jump(body),
        S::Switch { cases, .. } => cases.iter().any(|c| c.body.iter().any(contains_jump)),
        S::Try {
            body,
            catch,
            finally,
        } => {
            body.stmts.iter().any(contains_jump)
                || catch
                    .as_ref()
                    .is_some_and(|c| c.body.stmts.iter().any(contains_jump))
                || finally
                    .as_ref()
                    .is_some_and(|b| b.stmts.iter().any(contains_jump))
        }
        _ => false,
    }
}

/// Whether a loop body contains a `break` (conservatively, at any depth).
fn contains_break(s: &ast::Stmt) -> bool {
    use ast::StmtKind as S;
    match &s.kind {
        S::Break(_) => true,
        S::Block(b) => b.stmts.iter().any(contains_break),
        S::If { then, else_, .. } => {
            contains_break(then) || else_.as_deref().is_some_and(contains_break)
        }
        S::While { body, .. }
        | S::DoWhile { body, .. }
        | S::For { body, .. }
        | S::ForOf { body, .. }
        | S::ForIn { body, .. } => contains_break(body),
        S::Switch { cases, .. } => cases.iter().any(|c| c.body.iter().any(contains_break)),
        S::Labeled { body, .. } => contains_break(body),
        S::Try {
            body,
            catch,
            finally,
        } => {
            body.stmts.iter().any(contains_break)
                || catch
                    .as_ref()
                    .is_some_and(|c| c.body.stmts.iter().any(contains_break))
                || finally
                    .as_ref()
                    .is_some_and(|b| b.stmts.iter().any(contains_break))
        }
        _ => false,
    }
}

/// Whether every type parameter has a default (so the type arguments may
/// be left out entirely).
pub(crate) fn all_defaulted(params: &[ast::TypeParam]) -> bool {
    params.iter().all(|p| p.default.is_some())
}

/// Whether a class field is not a property of the object: a private field
/// `#x` or one the checker adds (`m#fn`, `x#cap`; as
/// `tsl_bytecode::is_hidden_field`).
pub(crate) fn hidden_field(name: &str) -> bool {
    name.starts_with('#') || name.ends_with("#fn") || name.ends_with("#cap")
}

/// The value of a variable declared without one: zero, `false`, or
/// `undefined` (for references it is never read before an assignment).
pub(crate) fn zero_value(t: Ty, span: Span) -> hir::Expr {
    let c = match t {
        Ty::I32 => hir::Const::I32(0),
        Ty::I64 => hir::Const::I64(0),
        Ty::U8 => hir::Const::U8(0),
        Ty::F32 => hir::Const::F32(0.0),
        Ty::F64 => hir::Const::F64(0.0),
        Ty::Bool => hir::Const::Bool(false),
        _ => hir::Const::Undefined,
    };
    hir::Expr {
        kind: ExprKind::Const(c),
        ty: t,
        span,
    }
}

/// Whether `v` is (or has as a conditional's branch) an object literal
/// whose properties are not those of object type `t`, required ones
/// included.
fn other_literal(v: &ast::Expr, t: Ty) -> bool {
    match &v.kind {
        ast::ExprKind::Cond { then, else_, .. } => {
            other_literal(then, t) || other_literal(else_, t)
        }
        ast::ExprKind::Object(props) => {
            let hir::TyKind::Object(fields) = t.kind() else {
                return false;
            };
            props
                .iter()
                .any(|(k, _)| !fields.iter().any(|f| f.0 == k.name))
                || fields.iter().any(|(n, ft)| {
                    !ft.has_member(Ty::Undefined) && !props.iter().any(|(k, _)| k.name == *n)
                })
        }
        _ => false,
    }
}
