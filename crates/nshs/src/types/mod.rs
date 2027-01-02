//! Name resolution and type checking.
//!
//! [`check`] turns a parsed [`ast::Module`] into a typed [`hir::Program`].
//! The rules are the ones in the design document (sections 1.3 and 1.5):
//! integer types are built in, only lossless numeric conversions are
//! implicit, numeric literals take their type from context.

mod accessor;
mod bigint;
mod builtin_args;
mod class;
mod classval;
mod closure;
mod constants;
mod defaults;
mod destructure;
mod early;
mod enums;
mod evolve;
mod expr;
mod flow;
mod fn_value;
mod generator;
mod generics;
mod hir_build;
mod hirwalk;
mod hostsigs;
mod iface;
mod init;
mod kinds;
mod late;
mod layout;
mod link;
mod linkkeys;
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
mod signature;
mod stdlib;
mod stmt;
mod symkeys;
mod synth;
mod thistype;
mod typeops;
mod views;

pub(crate) use builtin_args::checks_arguments;
use class::ClassInfo;
pub use hostsigs::{host_sigs, simple_host_type};
use iface::IfaceInfo;
pub use linkkeys::LinkInput;

use self::layout::{layouts_help, literal_layouts, NoteLayouts};
use crate::{
    diagnostics::{
        codes,
        map::{HashMap, HashSet},
        names::{as_written, LOCAL_NS},
        timing::{enabled as timing_on, part as prof, report as timing_report},
        Diagnostic, Diagnostics, Span,
    },
    hir,
    hir::{FuncId, GlobalId, HostFnId, HostSig, LabelId, LocalId, Ty},
    syntax::ast,
};

/// Modules with more items are not checked again when that can be helped: the
/// second check takes as long as the first. For literal layouts they are only
/// when constants do not convert without them, not to make reads faster.
const LARGE_MODULE: usize = 2_000;

/// Type checks a module. The program is only meaningful when the returned
/// diagnostics contain no errors.
pub fn check(module: &ast::Module, hosts: &[HostSig]) -> (hir::Program, Diagnostics) {
    check_linked(module, hosts, None)
}

/// [`check`], with `link` of a program that others can go on from: its
/// parts get keys (see `linkkeys`).
pub fn check_linked(
    module: &ast::Module,
    hosts: &[HostSig],
    link: Option<&LinkInput>,
) -> (hir::Program, Diagnostics) {
    if let Some(module) = enums::lift_computed(module) {
        return check_linked(&module, hosts, link);
    }
    if let Some((module, unknown)) = symkeys::resolve(module) {
        let (program, mut diags) = check_named(&module, hosts, link);
        for (name, span) in unknown {
            diags.push(
                Diagnostic::error(
                    codes::NOT_IMPLEMENTED,
                    format!("a member named by `{name}`, which is no constant string or symbol of a module"),
                )
                .with_span(span),
            );
        }
        return (program, diags);
    }
    check_named(module, hosts, link)
}

fn check_named(
    module: &ast::Module,
    hosts: &[HostSig],
    link: Option<&LinkInput>,
) -> (hir::Program, Diagnostics) {
    let (checker, diags) = check_layouts(module, hosts, link);
    finish(checker, diags)
}

/// Checks `module` with the constants in the layouts that suit their uses.
fn check_layouts<'a>(
    module: &'a ast::Module,
    hosts: &[HostSig],
    link: Option<&'a LinkInput>,
) -> (Checker<'a>, Diagnostics) {
    let check_with = |module, hosts, hints, note| check_with(module, hosts, link, hints, note);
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
        return (program, diags);
    }
    if std::env::var_os("NSHS_TIMINGS").is_some() {
        let errors: Vec<_> = diags
            .iter()
            .filter(|d| d.severity == crate::diagnostics::Severity::Error)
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
            return (program4, diags4);
        }
        chosen(1);
        return (program, diags);
    }
    let (program2, diags2, _) = check_with(module, hosts, hints.clone(), NoteLayouts::Never);
    if layouts_help(&diags, &diags2) {
        chosen(2);
        return (program2, diags2);
    }
    drop(program2);
    // Then the layouts of the files where they removed errors without
    // adding any (one constant's layout adding errors does not keep another
    // file's from removing some).
    use crate::diagnostics::map::{HashMap as Map, HashSet};
    let errors = |d: &Diagnostics| {
        let mut per: Map<crate::diagnostics::FileId, usize> = Map::default();
        for x in d
            .iter()
            .filter(|x| x.severity == crate::diagnostics::Severity::Error)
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
            d.severity == crate::diagnostics::Severity::Error && !before.contains(&(d.code, d.span))
        })
        .filter_map(|d| d.span.map(|s| s.file))
        .collect();
    if timing_on() {
        for d in diags2.iter().filter(|d| {
            d.severity == crate::diagnostics::Severity::Error && !before.contains(&(d.code, d.span))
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
            return (program3, diags3);
        }
    }
    // Then none: the constants read by name what they lack.
    let (program4, diags4, _) = check_with(module, hosts, HashMap::default(), NoteLayouts::Never);
    if layouts_help(&diags, &diags4) {
        chosen(4);
        return (program4, diags4);
    }
    chosen(1);
    (program, diags)
}

fn check_with<'a>(
    module: &'a ast::Module,
    hosts: &[HostSig],
    link: Option<&'a LinkInput>,
    hints: HashMap<Span, String>,
    note_layouts: NoteLayouts,
) -> (Checker<'a>, Diagnostics, Vec<(Span, String)>) {
    // (`NSHS_TIMINGS`: how long the phases and the slowest functions took.)
    let timing = std::env::var_os("NSHS_TIMINGS").is_some();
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
    c.link = link;
    c.layout_hints = hints;
    c.note_layouts = note_layouts;
    phase("new");
    c.collect();
    c.declare_lazy_runs();
    phase("collect");
    c.check_field_initializers();
    c.declared = true;
    phase("field initializers");
    c.check_implements();
    phase("implements");
    c.check_init();
    phase("init");
    let mut slowest: Vec<(std::time::Duration, String)> = Vec::new();
    c.check_bodies(timing.then_some(&mut slowest));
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
    let diags = c.take_diags();
    let found = std::mem::take(&mut c.found_layouts);
    (c, diags, found)
}

/// Local declarations are called in messages as in the source.
fn without_local_names(d: &mut Diagnostic) {
    let texts = [&mut d.message]
        .into_iter()
        .chain(&mut d.label)
        .chain(&mut d.notes)
        .chain(&mut d.help);
    for t in texts {
        if t.contains(LOCAL_NS) {
            *t = as_written(t);
        }
    }
}

/// The program of a check (only that of the check `check` keeps: the
/// interfaces' itables cost as much as checking the bodies), with the
/// diagnostics `diags` it gave and those of the functions made and checked
/// only now.
fn finish(mut c: Checker, mut diags: Diagnostics) -> (hir::Program, Diagnostics) {
    let started = std::time::Instant::now();
    let (ifaces, itables) = prof("finish: interfaces", || c.finish_ifaces());
    diags.extend(c.take_diags());
    diags.sort();
    diags.dedup();
    let program = c.finish(ifaces, itables);
    if timing_on() {
        eprintln!(
            "timing   check finish: {:.1} ms",
            started.elapsed().as_secs_f64() * 1000.0
        );
        prof_report();
    }
    (program, diags)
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
    /// An abstract method (`decl.methods[method]` of class `class`); its HIR
    /// stub is built when declared.
    AbstractMethod { class: usize, method: usize },
    /// Made by the compiler, with its HIR.
    Synthesized,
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
/// last cleared, and how often it ever was.
#[derive(Debug, Default)]
struct Tracked<T> {
    table: T,
    changed: bool,
    version: u32,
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
        self.version += 1;
        &mut self.table
    }
}

/// The type of built-in values, and the name, parameters and result of a member
/// of an interface.
type BuiltinEntry = (Ty, String, Vec<Ty>, Ty);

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
    /// Whether the literal being checked becomes an `any`: an empty array in
    /// it is an `unknown[]`.
    pub(crate) literal_to_any: bool,
    module: &'a ast::Module,
    hosts: Vec<HostSig>,
    diags: Diagnostics,
    funcs: Vec<FuncInfo>,
    /// How many of them `check_bodies` has checked.
    checked: usize,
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
    /// Intersections with an interface whose members are being resolved,
    /// each an interface that gets its members when they are known: by the
    /// interface, its parts.
    late_intersections: HashMap<usize, Vec<Ty>>,
    /// Object type aliases that refer to themselves: the interface each
    /// stands for (see `iface::resolve_alias`).
    recursive_aliases: HashMap<(usize, Vec<Ty>), usize>,
    /// The generic aliases whose bodies types are being matched against.
    unifying_aliases: Vec<(usize, Ty)>,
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
    /// The pairs of a property's type and the index signature's it must fit
    /// that `members_mismatch` is checking (assumed to fit inside: `{ [k:
    /// string]: Tree }` for `Tree`).
    index_fits_assumed: Vec<(Ty, Ty)>,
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
    /// For the identifier being checked: what is expected, when `missing_ok`
    /// was set (a variable closures assign is then read as declared,
    /// unchecked, if that will do).
    ident_missing_ok: Option<Ty>,
    /// For the property or index read being checked: set when
    /// `missing_ok` was (a dictionary entry is then `T | undefined`,
    /// elsewhere `T`, a `TypeError` when missing).
    dict_missing_ok: bool,
    /// Set for an inferred function result: a fresh union of literals is
    /// kept (see `check_expr`).
    keep_literal_unions: bool,
    /// The shape of a tuple in the result of the call being checked for
    /// inference, scoped to the expression that produces it.
    tuple_ret_hint: Option<generics::TupleHint>,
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
    /// The object types with an index signature, by their properties and
    /// the value type of it (`Checker::indexed_object`).
    indexed_objects: HashMap<(Vec<(String, Ty)>, Ty), Ty>,
    /// Those given to objects whose methods have wider results
    /// (`Checker::narrow_struct`), checked where they are called.
    narrowed_ifaces: HashSet<Ty>,
    /// Matching a class with one of `narrowed_ifaces`.
    narrow_results: bool,
    /// The classes whose objects are used as an object type with optional
    /// properties they may lack, with that type (trials among them), see
    /// `Checker::open_partial_ifaces`.
    partial_uses: HashSet<(usize, Ty)>,
    /// Interfaces opened by synthesized functions that are cached
    /// (`any_to_callable`): a speculation's undo of `opened_ifaces` keeps
    /// them, as the cached function stays.
    sticky_opened: HashSet<Ty>,
    /// The types whose functions' parameters were opened
    /// (`open_called_dynamically`).
    called_dynamically: HashSet<Ty>,
    /// What that opened (`open_dynamic_target`), not looked at again.
    given_dynamically: HashSet<Ty>,
    any_properties: expr::open::AnyProperties,
    /// Set when the program's parts get keys (see `linkkeys`).
    link: Option<&'a LinkInput>,
    /// The functions being checked, innermost last.
    checking: Vec<FuncId>,
    /// By lambda, the function whose code it is in.
    lambda_parents: HashMap<FuncId, FuncId>,
    /// See [`hir::Program::runs`].
    runs: Vec<(crate::diagnostics::FileId, GlobalId)>,
    /// Anonymous classes of object literal shapes.
    shape_classes: HashMap<Ty, usize>,
    /// What the object literals of each type have.
    literal_shapes: HashMap<Ty, std::rc::Rc<iface::object::LiteralShape>>,
    /// The hidden interfaces with the signatures of the generic methods
    /// classes declare, by class (see `Checker::class_members`).
    class_ifaces: HashMap<usize, usize>,
    /// Whether an object literal is said to be of its type with `as`, and
    /// the types of the properties of such ones, which may lack some.
    casting_literal: bool,
    partial_views: Vec<Ty>,
    /// What the object literals of a class type are made with, by class.
    class_literals: HashMap<usize, Option<iface::class_literal::ClassLiteral>>,
    /// Static types described for the runtime library
    /// (`hir::Program::types`), and their indices by type.
    types: Vec<hir::TypeDesc>,
    type_descs: HashMap<Ty, u32>,
    /// By type, the kinds of its values.
    kinds: HashMap<Ty, Option<kinds::Kinds>>,
    /// By object type, the names of its members.
    shapes: HashMap<Ty, std::rc::Rc<kinds::Shape>>,
    /// Whether to check what they tell (`NSHS_VERIFY_KINDS`).
    verify_kinds: bool,
    /// Interned constructor type interfaces (`[abstract] new (...) => R`).
    ctor_ifaces: HashMap<(Vec<Ty>, Ty, bool, bool), Ty>,
    /// `typeof C` structural interfaces, by class index.
    class_typeofs: HashMap<usize, Ty>,
    /// Companion class & singleton global for classes used as values.
    class_values: HashMap<usize, (usize, GlobalId)>,
    /// The global with the values of the classes, for `x.constructor`
    /// (`expr/class_objects.rs`), and `Boolean` as a value, once something asks
    /// for it.
    classes_used: Option<(GlobalId, hir::Expr)>,
    /// How many times the program takes the constructor of an `any` value as
    /// more than its name.
    constructors_of_any: usize,
    /// The resolved non-generic overload signatures of functions/methods.
    overloads: HashMap<FuncId, Vec<overload::Overload>>,
    /// The call or value being checked is of a function with a `this`
    /// parameter, given as its first (see `expr::fn_methods`).
    passing_this: bool,
    /// Whether the method call checked next has been given its receiver (see
    /// `call_with_receiver`).
    given_receiver: bool,
    /// The types of enums themselves (see `enum_object_type`).
    enum_types: HashSet<Ty>,
    /// The function types of several call signatures, with them.
    overloaded_types: HashMap<Ty, Vec<overload::MethodSig>>,
    /// Non-generic functions/methods whose overload signatures contain type
    /// parameters: `(outer_type_env, overload_sigs)`.
    generic_overloads: HashMap<FuncId, overload::GenericOverloads>,
    /// Type predicates (`x is T` / `asserts x is T` / `asserts cond`) on
    /// functions and methods.
    predicates: HashMap<FuncId, ResolvedPredicate>,
    /// Type predicates on `const` module-level arrow/function values.
    global_predicates: HashMap<GlobalId, ResolvedPredicate>,
    /// The function declarations with properties (see
    /// `crate::syntax::expando`): the name of the function of the object they
    /// are.
    expando_fns: HashMap<GlobalId, String>,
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
    body_diags: Vec<crate::diagnostics::Diagnostic>,
    /// While declaring a function's signature: the functions whose
    /// result `typeof` needs inferred (their bodies are checked later,
    /// see `late_sigs`).
    typeof_waits: Option<Vec<FuncId>>,
    /// While declaring a function's signature: whether `typeof` named a
    /// function of the module declared after it, or a parameter without a
    /// type has a default value that names something (resolved again once all
    /// are, see `late_sigs`).
    typeof_later: bool,
    /// Whether the default value of a parameter is checked for its type.
    param_default: bool,
    /// The functions that run the modules only `import()` reaches
    /// ([`ast::Module::lazy_modules`]), by the modules' namespaces.
    lazy_runs: HashMap<String, FuncId>,
    /// Functions whose signatures name `typeof` of a function without a
    /// declared result, or wait for other declarations: resolved during module
    /// initialization before item `ready` (after the module variables those
    /// bodies use).
    late_sigs: Vec<(FuncId, usize, usize)>,
    /// Versions of functions with a rest parameter for a number of
    /// arguments, by function and number (`None`: not possible; see
    /// `restspec`).
    rest_specs: HashMap<(FuncId, usize), Option<FuncId>>,
    /// The functions converting an `any` value to a type with function
    /// members (see `any_to_callable`), by type (`None`: it does not convert).
    any_casts: HashMap<Ty, Option<FuncId>>,
    /// See [`hir::Program::any_adapters`].
    any_adapters: HashMap<Ty, FuncId>,
    /// The functions converting an `any` value given for one of the type to
    /// a function of the standard library (see `argument_cast`).
    argument_casts: HashMap<Ty, FuncId>,
    /// Whether a type has primitive values in it (see `has_primitives`).
    primitives_in: HashMap<Ty, bool>,
    /// The number of rest arguments of such versions.
    rest_arity: HashMap<FuncId, usize>,
    /// See `hir::Program::rest_methods`.
    rest_methods: Vec<FuncId>,
    /// See `hir::Program::closures`.
    closures: Vec<(FuncId, hir::ClosureInfo)>,
    /// See `hir::Program::any_entries`, of the functions before
    /// `any_entries_of`.
    any_entries: Vec<(FuncId, FuncId)>,
    /// The closures among `hir::Program::predicates`.
    predicate_closures: Vec<FuncId>,
    any_entries_of: usize,
    /// The closures among those taking callbacks that are of no type called
    /// through `any` so far.
    uncalled_closures: Vec<FuncId>,
    /// The function types in `called_dynamically`, but those of
    /// `closures_only`: only the closures `closures_as_any` of those types
    /// are used as `any`.
    functions_as_any: Vec<Ty>,
    closures_only: HashSet<Ty>,
    closures_as_any: HashSet<FuncId>,
    /// Whether a function type converts to one of the first so many of
    /// `functions_as_any`.
    called_as: HashMap<Ty, (bool, usize)>,
    /// Imports of functions of native modules the prelude declares
    /// (`FnDecl::native`): the qualified local name and the declaration's
    /// item, bound once the functions are declared.
    native_imports: Vec<(ast::Ident, usize)>,
    /// Methods added to built-in prototypes (`FnDecl::proto`), by
    /// constructor name and method name.
    proto_methods: HashMap<(String, String), FuncId>,
    /// See [`Checker::builtin_entry`].
    builtin_entries: HashMap<BuiltinEntry, Option<FuncId>>,
    /// Built-in types (strings, arrays) whose values were converted to an
    /// interface: the type, the interface and where that happened first
    /// (see `Checker::builtin_mismatch`).
    builtin_impls: Vec<(Ty, Ty, Span)>,
    /// How much of the interfaces and conversions there was when
    /// `instantiate_builtin_impls` last looked at them.
    builtins_seen: [usize; 5],
    /// The array types and iterable interfaces an `any` may be of where it
    /// is used as one (see `arrays_as`), and strings likewise.
    opened_impls: HashSet<(Ty, Ty)>,
    /// By property, the classes that a union with others was narrowed to by
    /// its value.
    tags: HashMap<String, HashSet<usize>>,
    /// The iterable types whose values became ones of other interfaces, with
    /// these: so may what is in `opened_impls`.
    iterables_as: Vec<(Ty, Ty)>,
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
    /// The methods of prototypes used as values, by class (its number when
    /// the program declares it) and name.
    prototype_values: HashMap<(Option<usize>, String, String), hir::Expr>,
    /// Bound type parameters, innermost last.
    type_env: Vec<HashMap<String, Ty>>,
    /// The expected type of the call (the member read) being checked, by its
    /// span: type arguments not inferred from the arguments are inferred
    /// from it.
    pub(crate) call_expected: Option<(Span, Ty)>,
    /// Whether the call whose type arguments are inferred is tried with one
    /// of several overloads.
    pub(crate) of_overloads: bool,
    /// The `any` values used as of other types in the arguments of the call
    /// tried with an overload.
    any_uses: Option<overload::AnyUses>,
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
    /// While the types of a closure's parameters are found: what default
    /// values may use of the code around it.
    default_scope: defaults::Scope,
    /// The implicit type parameters [`ast::TYPEOF`] of the local classes and
    /// generic functions declared in the function being checked.
    typeof_params: HashMap<String, Ty>,
    /// The names of methods of object literals using `this` that may be
    /// called on another object than theirs (see [`prescan`]).
    borrowed_methods: HashSet<String>,
    /// Those of properties set to a method of a class (`{ f: a.m }`), which
    /// calls of the property call on its object.
    moved_methods: HashSet<String>,
    /// The members of the object types whose members were read.
    object_members: HashMap<Ty, std::rc::Rc<iface::Members>>,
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
    /// The accessor properties (`get x()` / `set x(v)`) of all objects.
    accessors: prescan::Accessors,
    /// Synthesized getter/setter thunks for plain fields implementing
    /// accessor-backed interface properties or abstract properties.
    field_accessor_thunks: HashMap<(usize, String, bool), FuncId>,
    /// See `Checker::function_member_thunk`.
    function_member_thunks: HashMap<(usize, String, signature::Signature), FuncId>,
    /// The `length` accessors of built-in values used as interface values,
    /// by type and whether it is the setter (`proto::length_thunk`).
    length_thunks: HashMap<(Ty, bool), FuncId>,
    /// The class `this` is in the versions subclasses have of static methods
    /// using it (`Checker::inherit_statics_of_this`).
    static_receivers: HashMap<FuncId, usize>,
    /// Those versions, by the method and that class.
    static_versions: HashMap<(FuncId, usize), FuncId>,
    /// The class whose static method is being called.
    static_callee: Option<usize>,
    /// Itable entries for class methods with another signature than the
    /// interface's method, by class, method and that signature.
    method_thunks: HashMap<(usize, FuncId, signature::Signature), FuncId>,
    /// Whether methods of one signature stand for ones of another (see
    /// `Checker::signature_fits`).
    signature_fits: HashMap<iface::conform::FitKey, Option<Vec<Ty>>>,
    /// Those being found out.
    fit_trials: Vec<iface::conform::FitKey>,
    /// Functions of one type as ones of another, with the interfaces their
    /// conversions open (see `signature`).
    fn_adapters: HashMap<(Ty, Ty, signature::AdapterSite), (FuncId, Vec<Ty>)>,
    /// Those being built.
    fn_adapter_trials: Vec<(Ty, Ty, signature::AdapterSite)>,
    /// Overrides with another signature than the method they override
    /// (see `overriding`); their bodies are built after checking.
    method_adapters: Vec<overriding::MethodAdapter>,
    /// The instances of generic classes used as others.
    views: views::Views,
    /// Depth of trial conversions (`can_coerce_to`), which use nothing.
    probing: u32,
    /// Synthesized getter thunks for optional interface methods implemented
    /// by real class methods or omitted (`undefined`).
    opt_method_thunks: HashMap<(usize, String, Ty), FuncId>,
    /// By class, the names of its fields and methods (see `itable_classes`).
    class_member_names: HashMap<usize, Vec<u32>>,
    /// A number for each of these names.
    member_ids: HashMap<String, u32>,
    /// Whether class fields' types fit interface members' (`field_type_fits`,
    /// the last part being `absent_ok`), kept once the program is checked.
    #[allow(clippy::type_complexity)]
    field_fits: Option<HashMap<(Ty, Ty, iface::conform::FieldUse, bool), bool>>,
    /// The classes matching the interfaces (`itable_classes`), kept likewise.
    matched: Option<HashMap<Ty, iface::itable::Matched>>,
    /// The entries for methods of other signatures, by name.
    mismatch_entries: HashMap<String, FuncId>,
    /// Where the classes and interfaces are named in their declarations: a
    /// type there is `this` (see [`thistype`]).
    self_names: HashSet<Span>,
    /// By enum used as a value, its object's variable and what makes it.
    enum_values: HashMap<usize, (GlobalId, hir::Expr)>,
    /// Whether mismatches with interfaces are found without their message.
    quiet_mismatch: bool,
    /// Whether a conversion is only tried ([`Checker::can_coerce_to`]): its
    /// errors are counted, not read, and have no text.
    trial: bool,
    /// The function types [`Checker::fn_field_converts`] is trying (a
    /// signature naming the interface being matched stops there).
    fn_field_trials: Vec<(Ty, Ty)>,
    enums: Vec<enums::EnumInfo>,
    /// The namespace of the code being checked (see `namespace`).
    ns: String,
    /// The variables captured by local classes (see `localclass`).
    class_captures: HashMap<usize, Vec<localclass::ClassCapture>>,
    /// The classes whose field initializers were checked (not instances).
    fields_inferred: HashSet<usize>,
    /// See [`Checker::settle_setters`].
    late_setters: Vec<late::LateSetter>,
    /// What generic methods of interfaces are called on classes (see
    /// `iface::generic`).
    generic_entries: HashMap<(usize, String, signature::Signature), Option<FuncId>>,
    contextual_types: HashMap<(usize, usize), Option<Ty>>,
    /// The classes and generic methods `generic_mismatch` is comparing.
    generic_fits_assumed: Vec<(usize, (usize, usize))>,
    /// Object types with generic methods, by where they are written and the
    /// type parameters in scope there.
    #[allow(clippy::type_complexity)]
    generic_objects: HashMap<(Span, String, Vec<(String, Ty)>), Vec<(Vec<ast::MemberSig>, Ty)>>,
    /// The classes of generic functions used as values for all type
    /// arguments, and the functions.
    named_functions: HashMap<usize, FuncId>,
    /// Some class has a static index signature (see `ast::STATIC_INDEX`).
    static_index: bool,
    /// See [`Checker::settle_defaults`].
    late_defaults: Vec<late::LateDefaults>,
    /// The captured variables of the class whose methods' parameter types are
    /// being found (see [`Checker::waits_for_captures`]).
    captures_waited: Option<Vec<String>>,
    /// While the type of a field is resolved: its class, and whether the type
    /// depends on the class's members (see `early`).
    own_members_of: Option<(usize, bool)>,
    /// The members of classes being resolved whose types are looked up.
    early_members: Vec<(usize, String)>,
    /// Likewise of interfaces (see `early_property`).
    early_properties: Vec<(usize, String)>,
    /// Whether the types of what the module declares are known.
    declared: bool,
    /// The variables local classes with type parameters capture, bound in
    /// each of their instances: by the class and the arguments of its
    /// implicit type parameters.
    template_captures: HashMap<(usize, Vec<Ty>), Vec<localclass::OuterVar>>,
    /// Literal values of properties declared with literal types, by
    /// object type and property (see `typeops`).
    discriminants: HashMap<(Ty, String), Vec<hir::Const>>,
    /// Compile-time constant values of `const` globals (for computed property
    /// keys).
    const_globals: HashMap<GlobalId, hir::Const>,
    /// The types of generic functions used as values without a function type
    /// to be an instance for: of `any` (`{ f }` with `function f<T>(x: T)`).
    any_instances: HashSet<Ty>,
    /// See [`stdlib::global_aliases`].
    global_aliases: Vec<String>,
    /// By the parameters of a function type whose last may be `undefined`,
    /// how many of them its functions have to be called with. (Function
    /// types do not tell `b?: T` from `b: T | undefined`: all of them where
    /// a program has both of the same types.)
    pub(crate) required_params: HashMap<Vec<Ty>, usize>,
    /// The array types that tuple types with rest elements are.
    variadic_tuples: HashSet<Ty>,
    /// The types of namespaces as values (`None`: not known, or being found).
    namespace_types: HashMap<usize, Option<Ty>>,
    /// The keys being mapped over in mapped types: parameter, key.
    mapped_keys: Vec<(String, String)>,
    /// Imports and export lists / re-exports of TS files, linked once the
    /// referenced names are declared; with the names already linked.
    import_links: Vec<link::ImportLink>,
    ts_exports: Vec<ast::ExportDecl>,
    linked_imports: HashSet<String>,
    /// Imported host modules bound as namespaces (`import * as M from
    /// "fs"`).
    host_namespaces: Vec<String>,
    /// Explicit export bindings of a module (`(module_ns, exported_name)`):
    /// `export { a as b }`, `export { ... } from`, `export * [as ns] from`.
    module_exports: Tracked<HashMap<(String, String), Binding>>,
    /// Qualified names in `module_scope` that came from `import` statements
    /// (not re-exported by `export *` unless explicitly exported).
    imported_locals: HashSet<String>,
    /// [`ast::Module::ns_exports`], to look names up in.
    ns_exports: HashSet<String>,
    /// Names whose import failed (reported once, as TypeScript, which
    /// types them `any`): by file, bound to an error value and type so
    /// that their uses report nothing more.
    failed_imports: HashSet<(crate::diagnostics::FileId, String)>,
    /// While checking the arguments of a call of an error value (whose
    /// parameters are unknown): lambdas' parameters typed as errors.
    error_args: u32,
    bound_methods: accessor::BoundMethods,
    /// The names of the methods called on `any` values.
    any_called: HashSet<String>,
    /// Whether a method was called by a name known only at run time
    /// (`a[name]()` of an `any` value): one of any name.
    any_called_by_key: bool,
    /// By class, its generic methods of these names: the slots of their
    /// instances of `any` ([`hir::Class::any_methods`]).
    any_methods: HashMap<usize, Vec<(String, u32)>>,
    /// The classes of classes that are values: [`hir::Class::shown`].
    shown_classes: HashMap<usize, String>,
    /// Whether the program asks for the names of the methods of classes.
    lists_methods: bool,
    /// The functions of those: one whose body does not fit `any` throws.
    any_method_fns: HashSet<FuncId>,
    /// Instances of generic methods by (class, method index, type
    /// arguments).
    method_instances: HashMap<(usize, usize, Vec<Ty>), FuncId>,
    class_instances: HashMap<(usize, Vec<Ty>), usize>,
    iface_instances: HashMap<(usize, Vec<Ty>), Ty>,
    alias_instances: HashMap<(usize, Vec<Ty>), Ty>,
    globals: Vec<GlobalInfo>,
    /// Maps a top-level `StmtKind::Let` module item index to its `GlobalId`.
    let_globals: HashMap<usize, GlobalId>,
    /// The items of `const`s that name a generic function again.
    renamed_generics: HashSet<usize>,
    /// Module variables declared with `var` (readable before their
    /// declaration runs, as `undefined`, when their type is written).
    var_globals: HashSet<GlobalId>,
    /// Those declared with `const`.
    constants: HashSet<GlobalId>,
    module_scope: Tracked<HashMap<String, Binding>>,
    /// By module variable, its names in `module_scope` and whether it can be
    /// assigned by them, of the version of the scope given.
    global_names: (u32, HashMap<GlobalId, Vec<(String, bool)>>),
    /// The functions whose check began, in order, each with the return type
    /// it had (see [`Self::undo_check`]).
    begun: Vec<(FuncId, Option<Ty>)>,
    /// Top-level names bound in `module_scope` by prelude declarations
    /// (user declarations may shadow them; see `declare_module_name`).
    pub(crate) prelude_names: HashSet<String>,
    /// The top-level names the root module declares or imports, when it is
    /// a module: other files do not see them.
    root_names: HashSet<String>,
    /// The variables with the objects that namespaces of the prelude are as
    /// values, and those telling whether these are made.
    namespace_objects: HashMap<usize, (GlobalId, GlobalId)>,
    /// Interfaces declared by the prelude (see `namespace::PRELUDE_NS`).
    pub(crate) prelude_ifaces: HashSet<usize>,
    /// Interfaces declared in global declaration files (see
    /// `declare_interface`).
    pub(crate) global_file_ifaces: HashSet<usize>,
    /// Set while `implicit_open` must not apply (see `check_expr_coerce`).
    pub(crate) no_implicit_open: bool,
    /// Whether an argument of a function of the standard library, or of a
    /// module of the host, is checked: an `any` is converted to the type of
    /// the parameter, as in JavaScript (see `builtin_args`).
    pub(crate) converts_any: bool,
    /// Whether the callback checked next takes the groups of a match, which
    /// TypeScript takes for strings all: `undefined` only where that is
    /// looked for.
    pub(crate) takes_groups: bool,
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
    /// What the module declares in its namespaces.
    declared_in: namespace::Declared,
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
    /// In static members: the class they are called on (`this`).
    static_this: Option<usize>,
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
    /// Where its variables are assigned.
    assigned: closure::Assigned,
    /// Where a closure is in the source.
    starts_at: u32,
    /// The function's own name and type, for recursion.
    self_name: Option<(String, Option<Ty>)>,
    /// Whether the closure referred to itself by `self_name`.
    self_used: bool,
    /// Narrowed types of paths at the current point (see `narrow`).
    narrow: HashMap<narrow::NKey, Ty>,
    /// What the function it is made in knew of the variables it captures,
    /// found when it first uses them: so not in `narrow`, which goes back to
    /// what it was before a branch.
    inherited: HashMap<narrow::NKey, Ty>,
    /// What was known at the jumps out of the statements being checked.
    jumps: flow::Jumps,
    /// What the code checked so far of the innermost loop assigns.
    given: flow::Given,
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
    /// In the first pass over a generator without a return type: the types
    /// found so far.
    inferred_yields: Option<generator::Inferred>,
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
    forward: HashMap<Span, Vec<(ast::Ident, LocalId)>>,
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
    /// The variables destructured from unions (see [`narrow::Parts`]).
    parts: Vec<narrow::Parts>,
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
    /// The class one of the names for those of the enclosing members is.
    fn class_ref(&self, name: &str) -> Option<usize> {
        match name {
            ast::STATIC_THIS => self.static_this,
            ast::ENCLOSING_CLASS => self.class_scope,
            _ => None,
        }
    }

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
            static_this: None,
            in_ctor: false,
            ctor_body_depth: 0,
            pending_setup: None,
            is_lambda: false,
            lexical_this: false,
            inherits_fields: false,
            captures: Vec::new(),
            boxed_names: HashSet::default(),
            assigned: Default::default(),
            starts_at: 0,
            self_name: None,
            self_used: false,
            narrow: HashMap::default(),
            inherited: HashMap::default(),
            jumps: Default::default(),
            given: Default::default(),
            effects: 0,
            fresh: HashMap::default(),
            var_scope: 0,
            var_locals: HashSet::default(),
            inferred_yields: None,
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
            parts: Vec::new(),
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
            literal_to_any: false,
            module,
            hosts: hosts.to_vec(),
            diags: Diagnostics::new(),
            funcs: Vec::new(),
            checked: 0,
            classes: Vec::new(),
            class_ids: Default::default(),
            class_fields: Default::default(),
            iface_ids: Default::default(),
            ifaces: Vec::new(),
            aliases: HashMap::default(),
            resolving_aliases: Vec::new(),
            late_intersections: HashMap::default(),
            recursive_aliases: HashMap::default(),
            unifying_aliases: Vec::new(),
            recursive_unions: HashMap::default(),
            anon_iface_ns: HashMap::default(),
            type_scope: Tracked::default(),
            type_lookup: std::cell::Cell::new(false),
            layout_hints: HashMap::default(),
            note_layouts: NoteLayouts::ByName,
            open_fit_assumed: Vec::new(),
            index_fits_assumed: Vec::new(),
            literal_spreads: HashMap::default(),
            found_layouts: Vec::new(),
            literal_globals: HashMap::default(),
            pattern_globals: HashMap::default(),
            missing_ok: false,
            index_missing_ok: false,
            ident_missing_ok: None,
            dict_missing_ok: false,
            keep_literal_unions: false,
            tuple_ret_hint: None,
            infer_literals: false,
            match_missing_ok: false,
            recursive_generic_unions: HashMap::default(),
            used_ifaces: Vec::new(),
            used_iface_ids: HashMap::default(),
            opened_ifaces: Vec::new(),
            indexed_objects: HashMap::default(),
            narrowed_ifaces: HashSet::default(),
            narrow_results: false,
            partial_uses: HashSet::default(),
            sticky_opened: HashSet::default(),
            called_dynamically: HashSet::default(),
            given_dynamically: HashSet::default(),
            any_properties: Default::default(),
            link: None,
            checking: Vec::new(),
            lambda_parents: HashMap::default(),
            runs: Vec::new(),
            shape_classes: HashMap::default(),
            literal_shapes: HashMap::default(),
            class_ifaces: HashMap::default(),
            casting_literal: false,
            partial_views: Vec::new(),
            class_literals: HashMap::default(),
            types: Vec::new(),
            type_descs: HashMap::default(),
            kinds: HashMap::default(),
            shapes: HashMap::default(),
            verify_kinds: std::env::var_os("NSHS_VERIFY_KINDS").is_some(),
            ctor_ifaces: HashMap::default(),
            class_typeofs: HashMap::default(),
            class_values: HashMap::default(),
            classes_used: None,
            constructors_of_any: 0,
            overloads: HashMap::default(),
            generic_overloads: HashMap::default(),
            overloaded_types: HashMap::default(),
            passing_this: false,
            given_receiver: false,
            enum_types: HashSet::default(),
            predicates: HashMap::default(),
            global_predicates: HashMap::default(),
            expando_fns: HashMap::default(),
            rec_guess: HashSet::default(),
            spec_depth: 0,
            contextual_void: HashSet::default(),
            body_diags: Vec::new(),
            typeof_waits: None,
            typeof_later: false,
            param_default: false,
            late_sigs: Vec::new(),
            lazy_runs: HashMap::default(),
            rest_specs: HashMap::default(),
            any_casts: HashMap::default(),
            any_adapters: HashMap::default(),
            argument_casts: HashMap::default(),
            primitives_in: HashMap::default(),
            rest_arity: HashMap::default(),
            rest_methods: Vec::new(),
            closures: Vec::new(),
            any_entries: Vec::new(),
            predicate_closures: Vec::new(),
            any_entries_of: 0,
            uncalled_closures: Vec::new(),
            functions_as_any: Vec::new(),
            closures_only: HashSet::default(),
            closures_as_any: HashSet::default(),
            called_as: HashMap::default(),
            native_imports: Vec::new(),
            proto_methods: HashMap::default(),
            builtin_entries: HashMap::default(),
            builtin_impls: Vec::new(),
            builtins_seen: [0; 5],
            opened_impls: HashSet::default(),
            tags: HashMap::default(),
            iterables_as: Vec::new(),
            array_upcasts: Vec::new(),
            guess_dependents: Vec::new(),
            outer: Vec::new(),
            adapters: HashMap::default(),
            prototype_values: HashMap::default(),
            type_env: Vec::new(),
            call_expected: None,
            of_overloads: false,
            any_uses: None,
            inst_sites: HashMap::default(),
            site: None,
            inst_depth: 0,
            func_inst_depth: HashMap::default(),
            class_inst_depth: HashMap::default(),
            resolving_generic_aliases: Vec::new(),
            typeof_locals: HashMap::default(),
            default_scope: defaults::Scope::default(),
            typeof_params: HashMap::default(),
            object_members: HashMap::default(),
            borrowed_methods: HashSet::default(),
            moved_methods: HashSet::default(),
            typeof_pending: HashSet::default(),
            on_demand_types: HashMap::default(),
            fn_instances: HashMap::default(),
            fillers: HashMap::default(),
            temps: 0,
            accessors: Default::default(),
            field_accessor_thunks: HashMap::default(),
            function_member_thunks: HashMap::default(),
            length_thunks: HashMap::default(),
            static_receivers: HashMap::default(),
            static_versions: HashMap::default(),
            static_callee: None,
            method_thunks: HashMap::default(),
            signature_fits: HashMap::default(),
            fit_trials: Vec::new(),
            fn_adapters: HashMap::default(),
            fn_adapter_trials: Vec::new(),
            method_adapters: Vec::new(),
            views: Default::default(),
            probing: 0,
            opt_method_thunks: HashMap::default(),
            class_member_names: HashMap::default(),
            member_ids: HashMap::default(),
            field_fits: None,
            matched: None,
            mismatch_entries: HashMap::default(),
            self_names: HashSet::default(),
            enum_values: HashMap::default(),
            quiet_mismatch: false,
            trial: false,
            fn_field_trials: Vec::new(),
            enums: Vec::new(),
            ns: String::new(),
            class_captures: HashMap::default(),
            fields_inferred: HashSet::default(),
            late_setters: Vec::new(),
            generic_entries: HashMap::default(),
            contextual_types: HashMap::default(),
            generic_fits_assumed: Vec::new(),
            generic_objects: HashMap::default(),
            named_functions: HashMap::default(),
            static_index: false,
            late_defaults: Vec::new(),
            captures_waited: None,
            own_members_of: None,
            early_members: Vec::new(),
            early_properties: Vec::new(),
            declared: false,
            template_captures: HashMap::default(),
            discriminants: HashMap::default(),
            const_globals: HashMap::default(),
            any_instances: HashSet::default(),
            global_aliases: stdlib::global_aliases(module),
            required_params: HashMap::default(),
            variadic_tuples: HashSet::default(),
            namespace_types: HashMap::default(),
            mapped_keys: Vec::new(),
            import_links: Vec::new(),
            ts_exports: Vec::new(),
            linked_imports: HashSet::default(),
            host_namespaces: Vec::new(),
            module_exports: Tracked::default(),
            imported_locals: HashSet::default(),
            ns_exports: module.ns_exports.iter().cloned().collect(),
            failed_imports: HashSet::default(),
            error_args: 0,
            bound_methods: HashMap::default(),
            any_called: HashSet::default(),
            any_called_by_key: false,
            any_methods: HashMap::default(),
            shown_classes: HashMap::default(),
            lists_methods: false,
            any_method_fns: HashSet::default(),
            method_instances: HashMap::default(),
            class_instances: HashMap::default(),
            iface_instances: HashMap::default(),
            alias_instances: HashMap::default(),
            globals: Vec::new(),
            let_globals: HashMap::default(),
            renamed_generics: HashSet::default(),
            var_globals: HashSet::default(),
            constants: HashSet::default(),
            module_scope: Tracked::default(),
            global_names: Default::default(),
            begun: Vec::new(),
            root_names: HashSet::default(),
            namespace_objects: HashMap::default(),
            prelude_names: HashSet::default(),
            prelude_ifaces: HashSet::default(),
            global_file_ifaces: HashSet::default(),
            no_implicit_open: false,
            converts_any: false,
            takes_groups: false,
            absent_ok: false,
            by_name_stack: Vec::new(),
            ns_merges: Vec::new(),
            declared_in: namespace::Declared::of(module),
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
        (self.diags.iter().skip(mark)).any(|d| d.severity == crate::diagnostics::Severity::Error)
    }

    fn new_label(&mut self) -> LabelId {
        self.next_label += 1;
        LabelId(self.next_label - 1)
    }

    /// Resolves the signature of function `id` if it waited for others'
    /// (see `late_sigs`): before its parameters' types are used.
    pub(crate) fn settle_sig(&mut self, id: FuncId) {
        self.settle_default_params(id);
        if let Some(i) = self.late_sigs.iter().position(|e| e.0 == id) {
            let (_, item, _) = self.late_sigs.remove(i);
            self.resolve_late_sig(id, item);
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
        // (For a declaration's `typeof f`: what the fields it reads are.)
        if !self.declared {
            self.check_field_initializers();
        }
        // (Its signature first, when it waited for others' results: the
        // body is checked with its parameters' types.)
        self.settle_sig(id);
        let info = &mut self.funcs[id.0 as usize];
        info.state = CheckState::InProgress;
        self.begun.push((id, info.ret));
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
        self.checking.push(id);
        // (The errors of its body are reported whoever asks for it.)
        let trial = std::mem::take(&mut self.trial);
        self.with_ns(ns, |this| {
            // (A function around it may be checked for other type arguments.)
            let typeof_params = this.typeof_params.clone();
            this.with_type_env(&env, |this| this.check_function_body(id));
            this.typeof_params = typeof_params;
        });
        self.trial = trial;
        self.checking.pop();
        self.inst_depth = outer_depth;
        self.site = outer_site;
        if self.any_method_fns.contains(&id) {
            self.fail_any_method(id, n_diags);
        }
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
            FuncSource::AbstractMethod { .. } | FuncSource::Synthesized => {
                unreachable!("built when declared")
            }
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
            ctx.static_this = self.static_receiver(id);
            ctx.boxed_names = closure::boxed_names(fparams, &fbody.stmts);
            ctx.assigned = closure::closure_assigned(fparams, &fbody.stmts);
            ctx.assigned_names = Some(closure::assigned_names(fparams, &fbody.stmts));
            let mut params: Vec<LocalId> = if this_class.is_some() {
                vec![LocalId(0)]
            } else {
                Vec::new()
            };
            let func_param_tys = self.funcs[id.0 as usize].params.clone();
            let inner = defaults::inner_defaults(fparams);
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
                } else if inner[i] && ty != Ty::Error {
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
        if let Some(c) = ctx.class_ref(name) {
            return Some(Binding::Class(c));
        }
        for scope in ctx.scopes.iter().rev() {
            if let Some(b) = scope.get(name) {
                return Some(*b);
            }
        }
        if self.is_class_capture(ctx, name) || ctx.is_lambda && self.is_outer_variable(name) {
            return None;
        }
        self.module_get(name)
    }

    /// Whether `name` is a variable of a function around the one being
    /// checked (which captures it when it uses it, see `capture`).
    fn is_outer_variable(&self, name: &str) -> bool {
        for f in self.outer.iter().rev() {
            if let Some(b) = f.scopes.iter().rev().find_map(|s| s.get(name)) {
                return matches!(b, Binding::Local { .. } | Binding::Captured(_));
            }
            if !f.is_lambda {
                return false;
            }
        }
        false
    }

    /// Checks the bodies of the functions made since the last time, with
    /// those of the functions made for them, until there are no new ones;
    /// how long each took is added to `took`.
    fn check_bodies(&mut self, mut took: Option<&mut Vec<(std::time::Duration, String)>>) {
        loop {
            while self.checked < self.funcs.len() {
                let i = self.checked;
                self.checked += 1;
                let started = took.is_some().then(std::time::Instant::now);
                self.ensure_checked(FuncId(i as u32), None);
                if let (Some(took), Some(started)) = (&mut took, started) {
                    took.push((started.elapsed(), self.funcs[i].name.clone()));
                }
            }
            // Checking can create new instances of generic functions and
            // classes, and of generic methods implementing generic interface
            // methods.
            let generics = self.instantiate_iface_generics();
            let builtins = self.instantiate_builtin_impls();
            let named = self.instantiate_any_methods();
            let values = self.value_constructors_of_any();
            let entries = self.build_any_entries();
            if !generics
                && !builtins
                && !named
                && !values
                && !entries
                && !self.build_method_adapters()
                && !self.build_views()
                && self.checked == self.funcs.len()
            {
                break;
            }
        }
    }

    /// The diagnostics so far, as they are reported.
    fn take_diags(&mut self) -> Diagnostics {
        let mut diags = std::mem::take(&mut self.diags);
        for d in std::mem::take(&mut self.body_diags) {
            diags.push(d);
        }
        // Uses of a name whose import failed (reported there; some uses are
        // checked before the imports are reported).
        if !self.failed_imports.is_empty() {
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
                !self.failed_imports.contains(&(span.file, name.to_string()))
            });
        }
        for d in diags.iter_mut() {
            without_local_names(d);
        }
        diags.sort();
        // Instances of generics may report the same problem more than once.
        diags.dedup();
        diags
    }

    /// The program, whose functions are all checked, with `ifaces` and
    /// `itables`.
    fn finish(mut self, ifaces: Vec<hir::Iface>, itables: Vec<hir::ITable>) -> hir::Program {
        prof("finish: class values", || self.prepend_class_value_inits());
        // Without promises there is nothing for the host to run.
        if !(self.classes.iter()).any(|k| k.name.starts_with("Promise<")) {
            const HOST: [&str; 3] = ["__runMicrotasks", "__runJobs", "__throwUnhandled"];
            for f in (self.funcs.iter_mut()).filter(|f| HOST.contains(&f.name.as_str())) {
                f.exported = false;
            }
        }
        let no_body =
            self.call_prelude_fn_hir(prelude::PreludeFn::NoBody, &[], Vec::new(), Span::default());
        let mut funcs: Vec<hir::Function> = Vec::new();
        let mut exports = Vec::new();
        let mut exported_names: HashSet<String> = HashSet::default();
        let prelude = &self.module.prelude_files;
        for (i, info) in self.funcs.iter_mut().enumerate() {
            // (The exports of the entry module: another module's,
            // `#m1.name`, are for the modules importing it. The host calls
            // functions of the prelude's, `__runJobs`, but none of its
            // namespaces.)
            let of_entry = info.name == "#default" || !info.name.starts_with('#');
            let of_prelude = |f: &hir::Function| prelude.contains(&f.span.file);
            let of_entry =
                of_entry && !(info.name.contains('.') && info.hir.as_ref().is_some_and(of_prelude));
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
            // (A generic function has none itself, only its instances do, nor
            // has a function of code that was only tried. None is called.)
            funcs.push(info.hir.take().unwrap_or_else(|| hir::Function {
                name: info.name.clone(),
                params: Vec::new(),
                ret: Ty::Error,
                locals: Vec::new(),
                body: vec![hir::Stmt::Expr(no_body.clone())],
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
        let mut init_func = self.init.take().expect("init checked");
        self.split_constants(&mut init_func, &mut funcs);
        let init = FuncId(funcs.len() as u32);
        funcs.push(init_func);
        let keys = self.program_keys(&mut funcs);
        let views = self.view_fns();
        let mut classes = self.finish_classes();
        for (c, &key) in classes.iter_mut().zip(&keys.classes) {
            c.key = key;
        }
        // (`asserts cond` narrows by what `cond` tests.)
        let mut predicates = std::mem::take(&mut self.predicate_closures);
        let declared = self.predicates.iter();
        predicates.extend(
            declared
                .filter(|(_, p)| p.target.is_some())
                .map(|(f, _)| *f),
        );
        predicates.sort_unstable_by_key(|f| f.0);
        hir::Program {
            closure_keys: keys.funcs,
            type_keys: keys.types,
            runs: std::mem::take(&mut self.runs),
            rest_methods: std::mem::take(&mut self.rest_methods),
            bound_methods: (std::mem::take(&mut self.bound_methods).into_iter())
                .map(|((class, name, _), func)| (func, (hir::ClassId(class as u32), name)))
                .collect(),
            closures: std::mem::take(&mut self.closures),
            any_entries: std::mem::take(&mut self.any_entries),
            predicates,
            any_adapters: std::mem::take(&mut self.any_adapters),
            funcs,
            classes,
            ifaces,
            itables,
            globals: self
                .globals
                .iter()
                .enumerate()
                .map(|(i, g)| hir::Global {
                    name: g.name.clone(),
                    ty: g.ty.unwrap_or(Ty::Error),
                    key: keys.globals.get(i).copied().unwrap_or(0),
                    constant: self.constants.contains(&GlobalId(i as u32)),
                })
                .collect(),
            init,
            exports,
            errors: self.error_classes(),
            views,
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
