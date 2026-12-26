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
mod hir_build;
mod hirwalk;
mod hostsigs;
mod iface;
mod init;
mod layout;
mod link;
mod localclass;
mod loops;
mod mapped;
mod namespace;
mod narrow;
mod objthis;
mod operator;
mod overload;
mod overriding;
mod prelude;
mod prescan;
mod proto;
mod regexp;
mod resolve;
mod restspec;
mod resumable;
mod stdlib;
mod stmt;
mod synth;
mod typeops;

use class::ClassInfo;
pub use hostsigs::host_sigs;
use iface::IfaceInfo;
use tsl_diagnostics::{
    codes,
    map::{HashMap, HashSet},
    timing::{enabled as timing_on, part as prof, report as timing_report},
    Diagnostic, Diagnostics, Span,
};
use tsl_hir as hir;
use tsl_hir::{FuncId, GlobalId, HostFnId, HostSig, LabelId, LocalId, Ty};
use tsl_syntax::ast;

use self::layout::{layouts_help, literal_layouts, NoteLayouts};

/// Modules with more items are checked again for literal layouts only when
/// constants do not convert without them, not to make reads faster: the
/// second check takes as long as the first.
const LARGE_MODULE: usize = 2_000;

/// Type checks a module. The program is only meaningful when the returned
/// diagnostics contain no errors.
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
        if !generics && !builtins && !c.build_method_adapters() {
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
    /// Calls `target` with the arguments `given`, computing the
    /// other ones from their defaults (see `defaults`).
    /// The default values are those declared by `from` (`target` itself,
    /// or the method it overrides when it declares none).
    Defaults {
        target: FuncId,
        given: defaults::Given,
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
    /// The same for instances of generic aliases (`type S<T> = T | S<T>[]`).
    recursive_generic_unions: HashMap<(usize, Vec<Ty>), Ty>,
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
    /// Functions filling in omitted arguments, by function, arguments given
    /// and the function that declares the default values.
    fillers: HashMap<(FuncId, defaults::Given, FuncId), FuncId>,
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
    fewer_params_thunks: HashMap<(FuncId, Vec<Ty>, Ty), FuncId>,
    /// Overrides with another signature than the method they override
    /// (see `overriding`); their bodies are built after checking.
    method_adapters: Vec<overriding::MethodAdapter>,
    /// Synthesized getter thunks for optional interface methods implemented
    /// by real class methods or omitted (`undefined`).
    opt_method_thunks: HashMap<(usize, String, Ty), FuncId>,
    /// By class, the names of its fields and methods (see `itable_classes`).
    class_member_names: HashMap<usize, Vec<String>>,
    /// Whether class fields' types fit interface members' (`field_type_fits`),
    /// kept once the program is checked.
    field_fits: Option<HashMap<(Ty, Ty, iface::conform::FieldUse), bool>>,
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
            fillers: HashMap::default(),
            temps: 0,
            accessor_names: HashSet::default(),
            field_accessor_thunks: HashMap::default(),
            length_thunks: HashMap::default(),
            fewer_params_thunks: HashMap::default(),
            method_adapters: Vec::new(),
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

    /// Whether an error was reported after the first `mark` diagnostics.
    pub(crate) fn has_errors_since(&self, mark: usize) -> bool {
        (self.diags.iter().skip(mark)).any(|d| d.severity == tsl_diagnostics::Severity::Error)
    }

    fn new_label(&mut self) -> LabelId {
        self.next_label += 1;
        LabelId(self.next_label - 1)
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
                given,
                from,
            } => {
                let f = self.check_defaults(id, target, given, from);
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
            ctx.boxed_names = closure::boxed_names(&fbody.stmts);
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

#[cfg(test)]
mod tests;

/// Whether every type parameter has a default (so the type arguments may
/// be left out entirely).
pub(crate) fn all_defaulted(params: &[ast::TypeParam]) -> bool {
    params.iter().all(|p| p.default.is_some())
}
