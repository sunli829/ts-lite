//! The global object as a value, and the built-in functions a program
//! replaces.
//!
//! `globalThis.x` where `x` is known when the program is compiled is `x`.
//! What a program reads of the object otherwise (`const g = globalThis as
//! any; g[name]`) it has at run time: every global by its name, and the
//! values of those whose names the program says (a program is not to have the
//! whole standard library for that; reading another is an error).
//!
//! The functions of the standard library are no variables:
//!
//! ```ts
//! Math.random = () => 0.5;
//! globalThis.fetch = async () => new Response("");
//! ```
//!
//! Those a program may assign become some: the function gets another name
//! ([`builtin`]), which the standard library's own code uses, and a variable
//! has its own. That is a property of the global object
//! ([`GlobalDecls::vars`]), a variable of the namespace or a static field of
//! the class.

use std::collections::{HashMap, HashSet};

use crate::{
    diagnostics::{names::builtin, FileId, Span},
    driver::names::item_name,
    syntax::{
        ast::*,
        visit::{self, VisitMut},
    },
};

/// The globals of the prelude that hosts give programs, not the language:
/// these are listed by `Object.keys(globalThis)`.
const OF_HOSTS: [&str; 5] = [
    "setTimeout",
    "setInterval",
    "clearTimeout",
    "clearInterval",
    "performance",
];

/// The constants of the global object no item declares.
const CONSTANTS: [&str; 4] = ["NaN", "Infinity", "undefined", GLOBAL_THIS];

/// The name of the global object.
const GLOBAL_THIS: &str = "globalThis";

/// The functions that write properties whose names they are given.
const WRITERS: [&str; 3] = ["defineProperty", "defineProperties", "assign"];

/// The modules of a program before they are one.
pub(crate) struct Modules<'a> {
    pub(crate) prelude: &'a mut [Module],
    /// The others, the root module last.
    pub(crate) own: Vec<&'a mut Module>,
    /// The global files that run.
    pub(crate) global_files: Vec<FileId>,
    /// The functions the host gives every module.
    pub(crate) hosts: Vec<&'a str>,
    /// The globals of the parts of the prelude that the program does not use.
    pub(crate) unused: Vec<&'static str>,
}

/// A global a program can name.
struct Global {
    name: String,
    kind: Kind,
    /// The file of the prelude or the global file that declares it.
    file: FileId,
    enumerable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A function that can become a variable.
    Function,
    /// A constant that can.
    Constant,
    Variable,
    Other,
}

/// What a program can replace, or read of the global object.
#[derive(Default)]
struct Known {
    globals: Vec<Global>,
    by_name: HashMap<String, usize>,
    /// The functions of the prelude's namespaces and classes: the name of
    /// that, their own, and whether they can become variables.
    members: Vec<(String, String, bool)>,
    /// All of these names.
    names: HashSet<String>,
}

/// Whether the type of `f` is one a variable can have.
fn plain_type(type_params: &[TypeParam], overloads: &[OverloadSig]) -> bool {
    type_params.is_empty() && overloads.is_empty()
}

impl Known {
    fn global(&mut self, new: Global, prelude: bool) {
        if let Some(&i) = self.by_name.get(&new.name) {
            let old = &mut self.globals[i];
            if prelude || old.file == new.file {
                // (`namespace Number` with `function Number`: an object that
                // is not the function alone.)
                old.kind = Kind::Other;
            } else {
                // (`console` of a global file, not the prelude's.)
                self.members.retain(|(of, ..)| *of != new.name);
                *old = new;
            }
            return;
        }
        let name = &new.name;
        self.by_name.insert(name.clone(), self.globals.len());
        self.names.insert(name.clone());
        self.globals.push(new);
    }

    fn add(&mut self, module: &Module, prelude: bool) {
        let public = |name: &str| !name.starts_with("__") && !name.contains('#');
        for item in &module.items {
            let Some(name) = item_name(item).filter(|n| public(n)) else {
                continue;
            };
            let kind = match item {
                Item::Function(f) if f.proto.is_some() || f.native.is_some() => continue,
                Item::Function(f) if plain_type(&f.type_params, &f.overloads) => Kind::Function,
                Item::Stmt(Stmt {
                    kind: StmtKind::Let { kind, init, .. },
                    ..
                }) => match (kind, init) {
                    (LetKind::Const, Some(_)) => Kind::Constant,
                    (LetKind::Const, None) => continue,
                    _ => Kind::Variable,
                },
                Item::Function(_) | Item::Class(_) | Item::Enum(_) => Kind::Other,
                _ => continue,
            };
            let Some((of, member)) = name.split_once('.') else {
                let class = matches!(item, Item::Class(_));
                let enumerable = match prelude {
                    true => OF_HOSTS.contains(&name),
                    false => !class,
                };
                let new = Global {
                    name: name.to_owned(),
                    kind,
                    file: module.file,
                    enumerable,
                };
                self.global(new, prelude);
                if let (Item::Class(c), true) = (item, prelude) {
                    for m in c.methods.iter().filter(|m| replaceable(m)) {
                        self.member(&c.name.name, &m.name.name, true);
                    }
                }
                continue;
            };
            let new = Global {
                name: of.to_owned(),
                kind: Kind::Other,
                file: module.file,
                enumerable: OF_HOSTS.contains(&of),
            };
            self.global(new, prelude);
            let function = matches!(item, Item::Function(_));
            if function && prelude && public(member) && !member.contains('.') {
                self.member(of, member, kind == Kind::Function);
            }
        }
    }

    fn member(&mut self, of: &str, name: &str, can: bool) {
        self.members.push((of.to_owned(), name.to_owned(), can));
        self.names.insert(name.to_owned());
    }
}

/// Whether a static field can be in the place of `m`.
fn replaceable(m: &MethodDecl) -> bool {
    m.is_static
        && m.access == Access::Public
        && plain_type(&m.type_params, &m.overloads)
        && !m.name.name.contains('#')
        && !m.name.name.starts_with("__")
        && m.ret.is_some()
        && !matches!(m.ret, Some(TypeExpr::Predicate(_)))
        && m.params.iter().all(|p| p.ty.is_some())
}

/// What a program does with the global object and what it writes.
struct Uses<'a> {
    known: &'a Known,
    /// Whether the global object is a value.
    object: bool,
    /// Whether the names of all its properties are asked for.
    all: bool,
    /// The properties of the names known that are written: of what (the last
    /// name of it, if it has any), and which.
    written: HashSet<(String, String)>,
    /// Whether properties are written whose names only the run knows.
    by_name: bool,
    /// The names known that are strings, or properties of object literals.
    literals: HashSet<String>,
    /// The globals that are values themselves (not called, nor read a
    /// property of).
    values: HashSet<String>,
    /// The properties of other names that are written, and of what.
    added: Vec<(String, String)>,
}

/// `e` without what only its type has.
fn plain(e: &Expr) -> &Expr {
    match &e.kind {
        ExprKind::As { expr, .. } | ExprKind::Satisfies { expr, .. } => plain(expr),
        ExprKind::NonNull(expr) => plain(expr),
        _ => e,
    }
}

fn is_global_this(e: &Expr) -> bool {
    matches!(&plain(e).kind, ExprKind::Ident(id) if id.name == GLOBAL_THIS)
}

fn text(e: &Expr) -> Option<&String> {
    match &e.kind {
        ExprKind::Str(s) => Some(s),
        _ => None,
    }
}

impl Uses<'_> {
    /// Notes that `target` is assigned.
    fn write(&mut self, target: &Expr) {
        let (object, name) = match &target.kind {
            ExprKind::Member {
                object, property, ..
            } => (object, &property.name),
            ExprKind::Index { object, index, .. } => match text(index) {
                Some(name) => (object, name),
                None => return self.by_name = true,
            },
            ExprKind::As { expr, .. } | ExprKind::NonNull(expr) => return self.write(expr),
            _ => return,
        };
        let of = match &plain(object).kind {
            ExprKind::Ident(id) => id.name.clone(),
            ExprKind::Member { property, .. } => property.name.clone(),
            ExprKind::Index { index, .. } => text(index).cloned().unwrap_or_default(),
            _ => String::new(),
        };
        self.write_property(of, name);
    }

    fn write_property(&mut self, of: String, name: &str) {
        if self.known.names.contains(name) {
            self.written.insert((of, name.to_owned()));
        } else if !self.added.iter().any(|(o, n)| *o == of && n == name) {
            self.added.push((of, name.to_owned()));
        }
    }

    /// Notes what a call of one of [`WRITERS`] writes to the global object.
    fn define(&mut self, args: &[Expr]) {
        let [object, what, ..] = args else { return };
        if !is_global_this(object) {
            return;
        }
        let of = || GLOBAL_THIS.to_owned();
        match &what.kind {
            ExprKind::Str(name) => self.write_property(of(), name),
            ExprKind::Object(props) => {
                for (name, _) in props {
                    self.write_property(of(), &name.name);
                }
            }
            _ => {}
        }
    }

    fn literal(&mut self, name: &str) {
        if self.known.names.contains(name) {
            self.literals.insert(name.to_owned());
        }
    }

    /// Whether member `name` of `of` may be assigned, `value` telling
    /// whether that is a value some other name may have.
    fn may_write(&self, of: &str, name: &str, value: bool) -> bool {
        let is = |(o, n): &(String, String)| n == name && (value || o == of);
        self.written.iter().any(is) || value && self.by_name && self.literals.contains(name)
    }
}

impl VisitMut for Uses<'_> {
    fn visit_pattern(&mut self, p: &mut Pattern) {
        if let Pattern::Target(target) = p {
            self.write(target);
        }
        visit::walk_pattern(self, p);
    }

    fn visit_expr(&mut self, e: &mut Expr) {
        let named = |e: &Expr| matches!(plain(e).kind, ExprKind::Ident(_));
        match &mut e.kind {
            ExprKind::Assign { target, .. } => self.write(target),
            ExprKind::Member { object, .. } if named(object) => return,
            ExprKind::Index { object, index, .. }
                if is_global_this(object) && text(index).is_some() =>
            {
                return;
            }
            ExprKind::Binary {
                op: BinaryOp::In,
                lhs,
                rhs,
            } if is_global_this(rhs) && text(lhs).is_some() => return,
            ExprKind::Unary {
                op: UnaryOp::Delete,
                expr,
            } => self.write(expr),
            ExprKind::Unary {
                op: UnaryOp::TypeOf,
                expr,
            } if is_global_this(expr) => return,
            ExprKind::Call { callee, args, .. } => {
                if let ExprKind::Member {
                    object, property, ..
                } = &callee.kind
                {
                    let name = property.name.as_str();
                    let sets =
                        || matches!(&object.kind, ExprKind::Ident(of) if of.name == "Reflect");
                    if WRITERS.contains(&name) || name == "set" && sets() {
                        self.by_name = true;
                        self.define(args);
                    }
                    self.all |= property.name == "getOwnPropertyNames"
                        && args.first().is_some_and(is_global_this);
                }
                if named(callee) {
                    return args.iter_mut().for_each(|a| self.visit_expr(a));
                }
            }
            ExprKind::Ident(id) if id.name == GLOBAL_THIS => self.object = true,
            ExprKind::Ident(id) if self.known.by_name.contains_key(&id.name) => {
                self.values.insert(id.name.clone());
            }
            ExprKind::Str(name) => self.literal(name),
            ExprKind::Object(props) => props.iter().for_each(|(name, _)| self.literal(&name.name)),
            ExprKind::ObjectComputed(entries) => {
                for entry in entries {
                    if let ObjEntry::Named(name, _) = entry {
                        self.literal(&name.name);
                    }
                }
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }
}

/// A statement a program has besides its sources: of the prelude, or after
/// the code of the global file it is for.
type Code = (Option<FileId>, String);

/// Prepares `modules` for what the program does with the global object and
/// the functions of the prelude: what the program has besides for that.
/// `texts`: the sources of its files.
pub(crate) fn expand(modules: &mut Modules, texts: &[&str]) -> Vec<Code> {
    let mut known = Known::default();
    for m in modules.prelude.iter() {
        known.add(m, true);
    }
    for m in &modules.own {
        if modules.global_files.contains(&m.file) {
            known.add(m, false);
        }
    }
    for name in &modules.hosts {
        let new = Global {
            name: (*name).to_owned(),
            kind: Kind::Other,
            file: FileId(u32::MAX),
            enumerable: true,
        };
        known.global(new, false);
    }
    let mut uses = Uses {
        known: &known,
        object: false,
        all: false,
        written: HashSet::new(),
        by_name: false,
        literals: HashSet::new(),
        values: HashSet::new(),
        added: Vec::new(),
    };
    for m in &mut modules.own {
        let defaults = m.default_exports.iter().map(|(_, name)| name.clone());
        uses.values.extend(defaults);
        uses.visit_module(m);
    }

    // (Each by itself: a program that goes on from one that runs does not run
    // what that has.)
    let mut out: Vec<Code> = Vec::new();
    let mut refused = Vec::new();
    for (of, name, can) in &known.members {
        let own = uses.values.contains(of);
        // (Of its own object: any, by a name only the run knows.)
        if !uses.may_write(of, name, uses.object || own) && !(own && uses.by_name) {
            continue;
        }
        match can {
            true => replace_member(modules, of, name, &mut out),
            false => refused.push(format!("{of}.{name}")),
        }
    }
    let mut kept = Vec::new();
    for (i, global) in known.globals.iter().enumerate() {
        let can = matches!(global.kind, Kind::Function | Kind::Constant);
        if !can || !uses.may_write(GLOBAL_THIS, &global.name, uses.object) {
            kept.push(i);
            continue;
        }
        replace_global(modules, global);
        if global.kind == Kind::Function {
            let (name, own, listed) = (&global.name, builtin(&global.name), global.enumerable);
            let code = format!("__globalValue(\"{name}\", {own}, {listed});\n");
            out.push((None, code));
        }
    }
    if uses.object {
        let words: HashSet<&str> = (texts.iter())
            .flat_map(|t| t.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$'))
            .collect();
        let mut others = modules.unused.clone();
        others.retain(|name| !known.by_name.contains_key(*name));
        let access = |name: &str, write: &str, listed: bool| {
            format!("__globalAccess(\"{name}\", () => {name}, {write}, {listed});\n")
        };
        for name in CONSTANTS {
            out.push((None, access(name, "undefined", false)));
        }
        for &i in &kept {
            let global = &known.globals[i];
            let name = &global.name;
            if !uses.all && !global.enumerable && !words.contains(name.as_str()) {
                others.push(name);
                continue;
            }
            let set = format!("(value: any): void => {{ {name} = value; }}");
            let write = match global.kind {
                Kind::Variable => &set,
                _ => "undefined",
            };
            let code = access(name, write, global.enumerable);
            let file = Some(global.file).filter(|f| {
                matches!(global.kind, Kind::Variable | Kind::Constant)
                    && modules.global_files.contains(f)
            });
            out.push((file, code));
        }
        out.push((None, format!("__globalNames({others:?});\n")));
    }
    // (A property the program adds has a bare name too. Last: what `declare
    // global` says of one comes before.)
    let root = modules.own.last_mut().expect("the root module");
    for (of, name) in &uses.added {
        if of == GLOBAL_THIS || uses.object {
            let any = Ident {
                name: "any".into(),
                span: Span::default(),
            };
            let var = (name.clone(), TypeExpr::Named(any), String::new());
            root.global.vars.push(var);
        }
    }
    root.refused = refused;
    out
}

/// Makes function `name` of `of`, a namespace or a class of the prelude, a
/// variable of that.
fn replace_member(modules: &mut Modules, of: &str, name: &str, out: &mut Vec<Code>) {
    let full = format!("{of}.{name}");
    let own = builtin(name);
    for m in modules.prelude.iter_mut() {
        for item in &mut m.items {
            match item {
                Item::Function(f) if f.name.name == full => {
                    f.name.name = builtin(&full);
                    m.ns_exports.retain(|n| *n != full);
                    m.replaced.push(full.clone());
                    let code =
                        format!("namespace {of} {{ export let {name}: typeof {own} = {own}; }}\n");
                    out.push((None, code));
                    return;
                }
                Item::Class(c) if c.name.name == of => {
                    let found = c
                        .methods
                        .iter()
                        .position(|m| m.is_static && m.name.name == name);
                    let Some(i) = found else { continue };
                    let field = static_field(&mut c.methods[i], &c.name);
                    c.fields.push(field);
                    let mut calls = OwnCalls { of, name };
                    modules
                        .prelude
                        .iter_mut()
                        .for_each(|m| calls.visit_module(m));
                    return;
                }
                _ => {}
            }
        }
    }
}

/// The static field in the place of method `m` of `class`, which gets
/// another name.
fn static_field(m: &mut MethodDecl, class: &Ident) -> FieldDecl {
    let (name, span) = (m.name.clone(), m.name.span);
    m.name.name = builtin(&name.name);
    let optional = |p: &Param| p.optional || p.default.is_some();
    let param = |p: &Param| {
        let ty = p.ty.clone().expect("a replaceable method");
        match optional(p) {
            true => {
                let undefined = Ident {
                    name: "undefined".into(),
                    span,
                };
                TypeExpr::Union(vec![ty, TypeExpr::Named(undefined)], span)
            }
            false => ty,
        }
    };
    let ty = TypeExpr::Func {
        params: m.params.iter().map(param).collect(),
        required: required_params(&m.params),
        rest: m.params.last().is_some_and(|p| p.rest),
        ret: Box::new(m.ret.clone().expect("a replaceable method")),
        span,
    };
    let expr = |kind| Expr { kind, span };
    let init = expr(ExprKind::Member {
        object: Box::new(expr(ExprKind::Ident(class.clone()))),
        property: m.name.clone(),
        optional: false,
    });
    FieldDecl {
        name,
        ty: Some(ty),
        init: Some(init),
        is_static: true,
        readonly: false,
        optional: false,
        definite: false,
        declared: false,
        access: Access::Public,
        span,
    }
}

/// Has the prelude's own calls of a static method go on calling it.
struct OwnCalls<'a> {
    of: &'a str,
    name: &'a str,
}

impl VisitMut for OwnCalls<'_> {
    fn visit_expr(&mut self, e: &mut Expr) {
        visit::walk_expr(self, e);
        if let ExprKind::Member {
            object, property, ..
        } = &mut e.kind
        {
            let is = matches!(&object.kind, ExprKind::Ident(id) if id.name == self.of);
            if is && property.name == self.name {
                property.name = builtin(self.name);
            }
        }
    }
}

/// Makes `global`, a function or a constant, a property of the global object.
fn replace_global(modules: &mut Modules, global: &Global) {
    let (name, own) = (&global.name, builtin(&global.name));
    let prelude = modules.prelude.iter_mut();
    let mut all = prelude.chain(modules.own.iter_mut().map(|m| &mut **m));
    let Some(module) = all.find(|m| m.file == global.file) else {
        return;
    };
    for item in &mut module.items {
        let declared = match item {
            Item::Function(f) if f.name.name == *name => &mut f.name,
            Item::Stmt(Stmt {
                kind:
                    StmtKind::Let {
                        name: declared,
                        init: Some(init),
                        ..
                    },
                ..
            }) if declared.name == *name => {
                let span = init.span;
                let expr = |kind| Expr { kind, span };
                let value = std::mem::replace(init, expr(ExprKind::Null));
                let callee = expr(ExprKind::Ident(Ident::prelude("__globalInit", span)));
                let args = vec![
                    expr(ExprKind::Str(name.clone())),
                    value,
                    expr(ExprKind::Bool(global.enumerable)),
                ];
                init.kind = ExprKind::Call {
                    optional: false,
                    callee: Box::new(callee),
                    type_args: Vec::new(),
                    args,
                };
                declared
            }
            _ => continue,
        };
        declared.name = own;
        let ty = TypeExpr::TypeOf(declared.clone());
        module.global.vars.push((name.clone(), ty, String::new()));
        module.replaced.push(name.clone());
        return;
    }
}

/// The globals that `text`, a part of the prelude, declares.
pub(crate) fn declared(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|line| {
        let (what, rest) = line.split_once(' ')?;
        if !matches!(what, "class" | "function" | "namespace") || rest.starts_with("__") {
            return None;
        }
        let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_')?;
        Some(&rest[..end])
    })
}
