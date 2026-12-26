//! The ts-lite AST.
//!
//! It only represents constructs that ts-lite supports; everything else is
//! rejected with a diagnostic while lowering from the oxc AST. Nodes own
//! their children, so later stages do not deal with arena lifetimes.

use tsl_diagnostics::{FileId, Span};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Module {
    pub file: FileId,
    pub items: Vec<Item>,
    /// Declarations inside `namespace N { ... }` are module items named
    /// `N.x`; this lists the namespaces (qualified names) and, for each
    /// statement item inside one, its item index and namespace.
    pub namespaces: Vec<String>,
    pub stmt_ns: Vec<(usize, String)>,
    /// The qualified names of the values a namespace exports (`N.f` for
    /// `namespace N { export function f() {} }`, nested namespaces too).
    pub ns_exports: Vec<String>,
    /// `export default name`: namespace (empty at the top level), name.
    pub default_exports: Vec<(String, String)>,
    /// The files of the prelude (set by the driver).
    pub prelude_files: Vec<FileId>,
    /// The global declaration files (a project's `files`): a module's own
    /// top-level declarations hide theirs.
    pub global_files: Vec<FileId>,
    /// Virtual TypeScript modules loaded by the driver: `(internal_ns,
    /// logical_name)`. Used by the type checker to enforce private native
    /// module visibility.
    pub virtual_modules: Vec<(String, String)>,
    /// Ambient modules (`declare module "name" { ... }`): the module name
    /// (a pattern with one `*` for wildcard modules) and the namespace its
    /// declarations are in. The driver resolves imports of the name to it.
    pub ambient_modules: Vec<(String, String)>,
    /// Module augmentations (`declare module "name" { ... }` in a module
    /// file): the module name and the namespace the declarations are in.
    /// The driver gives their interfaces to the module (see
    /// `Item::Interface`; they merge with its declarations).
    pub augmentations: Vec<(String, String)>,
    /// Functions a syntax transform made that stand for an expression of
    /// the source (nsh's JSX props as getters), by span: they keep the
    /// narrowing of the code around them (`c.icon ? <Icon name={c.icon} />
    /// : null` narrows `c.icon` in the getter, as tsc reads the source).
    pub narrowing_fns: Vec<Span>,
}

impl Module {
    /// A module of `file` without declarations.
    pub fn empty(file: FileId) -> Module {
        Module {
            file,
            ..Module::default()
        }
    }

    /// The namespace of an imported file's declarations (`#mK`), if it is
    /// one: its top-level names are `#mK.name`.
    pub fn module_ns(&self) -> Option<&str> {
        self.namespaces
            .first()
            .map(String::as_str)
            .filter(|n| n.starts_with("#m") && !n.contains('.'))
    }

    /// Puts the items of `other` (parsed in the same namespace, as with
    /// `parse_in(file, text, module_ns)`) before this module's.
    pub fn prepend(&mut self, other: Module) {
        let n = other.items.len();
        for (i, _) in &mut self.stmt_ns {
            *i += n;
        }
        let mut stmt_ns = other.stmt_ns;
        stmt_ns.append(&mut self.stmt_ns);
        self.stmt_ns = stmt_ns;
        let mut items = other.items;
        items.append(&mut self.items);
        self.items = items;
        for ns in other.namespaces {
            if !self.namespaces.contains(&ns) {
                self.namespaces.push(ns);
            }
        }
        self.ns_exports.extend(other.ns_exports);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Function(FnDecl),
    Class(ClassDecl),
    Interface(InterfaceDecl),
    /// `type Name<T> = Type;`
    TypeAlias {
        name: Ident,
        type_params: Vec<TypeParam>,
        ty: TypeExpr,
        span: Span,
    },
    /// A top-level statement; these run in order when the module is loaded.
    Stmt(Stmt),
    /// `import { a, b as c } from "source";`
    Import(ImportDecl),
    /// `export { a as b }`, `export { a } from "source"`, `export * [as ns]
    /// from "source"`.
    Export(ExportDecl),
    /// `enum Name { A, B = 2 }` (also `const enum`).
    Enum(EnumDecl),
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: Ident,
    /// Members and their initializers.
    pub members: Vec<(Ident, Option<Expr>)>,
    pub exported: bool,
    pub span: Span,
}

/// A function declared in a declaration file (`.d.ts`): `declare function
/// f(...): T;` or `export function f(...): T;` inside `declare module "m"`.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredFn {
    pub module: Option<String>,
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret: TypeExpr,
    pub span: Span,
}

/// A class declared in a declaration file: a host class with an optional
/// constructor and methods.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredClass {
    pub module: Option<String>,
    pub name: Ident,
    pub ctor: Option<Vec<Param>>,
    pub methods: Vec<DeclaredFn>,
    pub span: Span,
}

/// An item of a declaration file.
#[derive(Debug, Clone, PartialEq)]
pub enum Declared {
    Fn(DeclaredFn),
    Class(DeclaredClass),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportDecl {
    /// The module specifier, e.g. `host:math` or `./util`.
    pub source: String,
    pub source_span: Span,
    pub names: Vec<ImportName>,
    /// `import d from "..."`: the local name of the default export.
    pub default: Option<Ident>,
    /// `import * as m from "..."`
    pub namespace: Option<Ident>,
    /// The namespace of the importing code (see `Module::namespaces`).
    pub ns: String,
    /// For an imported TS file: the namespace its declarations were
    /// placed in (set by the driver, which loads the file).
    pub module_ns: Option<String>,
    pub span: Span,
}

/// One imported name: `imported` or `imported as local`.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportName {
    pub imported: Ident,
    pub local: Ident,
}

/// `export { a, b as c }`, `export { a, b as c } from "./m"`,
/// `export * from "./m"`, or `export * as ns from "./m"`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportDecl {
    /// Source module specifier (`None` for local `export { ... }`).
    pub source: Option<String>,
    pub source_span: Span,
    /// Named specifiers: `(local_or_imported, exported)`.
    pub names: Vec<ExportName>,
    /// `export * from "..."` (`Some(None)`) or `export * as ns from "..."`
    /// (`Some(Some(ns))`).
    pub all: Option<Option<Ident>>,
    /// The namespace of the exporting module (`""` at root, `"#mK"` in
    /// imported files).
    pub ns: String,
    /// For a re-export from a TS file: the target file's namespace (set by
    /// the driver).
    pub module_ns: Option<String>,
    pub span: Span,
}

/// One exported name: `local` or `local as exported`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportName {
    pub local: Ident,
    pub exported: Ident,
}

/// The prefix of a name in synthesized code that refers to a top-level
/// prelude declaration whatever user code declares (see [`Ident::prelude`]).
pub const PRELUDE_REF: &str = "#prelude.";

pub use tsl_diagnostics::names::CALL_MEMBER;

/// The type of `let x!: T;` (a definite assignment assertion): `#definite<T>`,
/// `T` (a local variable holds `T | undefined`, checked when read before an
/// assignment is known).
pub const DEFINITE_TYPE: &str = "#definite";

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

impl Ident {
    /// An identifier for the prelude's top-level declaration `name`, for
    /// code the compiler synthesizes (user code may shadow `name`).
    pub fn prelude(name: &str, span: Span) -> Ident {
        Ident {
            name: format!("{PRELUDE_REF}{name}"),
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// Overload signatures written before the implementation (`function
    /// f(x: number): number;`); callers see these instead of the
    /// implementation's own signature.
    pub overloads: Vec<OverloadSig>,
    pub body: Block,
    pub exported: bool,
    /// `function*`: `ret` is `Generator<T>`.
    pub generator: bool,
    /// `async function`: `ret` is `Promise<T>`.
    pub is_async: bool,
    /// The last parameter is a rest parameter `...xs` used only as `for
    /// (... of xs)` (at least once) and `xs.length`, not assigned, shadowed
    /// or referenced from a nested function: a call with a fixed number of
    /// arguments may use a version with one parameter per argument and the
    /// loops unrolled (see `tsl_types` `restspec`).
    pub rest_unrollable: bool,
    /// A function of a native module declared in the prelude (`declare
    /// module "native:m" { export function f<T>(x: T): T; }`): the module
    /// and the exported name. It has no body; calls are the module's
    /// primitive, with the types written here. The function is named
    /// `native:m#f`.
    pub native: Option<(String, String)>,
    /// A method given to a built-in type by `X.prototype.m = function (this:
    /// T, ...) { ... };` at the top level: `X` and `m`. Parameter 0 is the
    /// receiver, named `#this` (`this` in the body reads it); calls
    /// `x.m(...)` on a value of the type `X` denotes call this function,
    /// named `X#prototype#m`.
    pub proto: Option<(String, String)>,
    pub span: Span,
}

/// An overload signature of a function or method.
#[derive(Debug, Clone, PartialEq)]
pub struct OverloadSig {
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub ret: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceDecl {
    pub name: Ident,
    pub type_params: Vec<TypeParam>,
    /// Base interfaces and their type arguments.
    pub extends: Vec<(Ident, Vec<TypeExpr>)>,
    pub members: Vec<MemberSig>,
    /// The value type of a string index signature declared with other
    /// members in a declaration file (`[key: string]: unknown`): the type
    /// of the properties it does not declare, read by name.
    pub index: Option<TypeExpr>,
    pub span: Span,
}

/// A member of an interface or object type literal.
#[derive(Debug, Clone, PartialEq)]
pub enum MemberSig {
    Property {
        name: Ident,
        ty: TypeExpr,
        readonly: bool,
        /// `x?: T`
        optional: bool,
    },
    Method {
        name: Ident,
        type_params: Vec<TypeParam>,
        params: Vec<Param>,
        ret: TypeExpr,
    },
    /// `new (...params): Ret`
    Ctor {
        params: Vec<Param>,
        ret: TypeExpr,
        span: Span,
    },
}

/// A type parameter `T` or `T extends Constraint`.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeParam {
    pub name: Ident,
    pub constraint: Option<TypeExpr>,
    /// `T = Default`
    pub default: Option<TypeExpr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Public,
    Protected,
    Private,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDecl {
    pub name: Ident,
    pub type_params: Vec<TypeParam>,
    /// The base class and its type arguments.
    pub extends: Option<(Ident, Vec<TypeExpr>)>,
    /// Implemented interfaces and their type arguments.
    pub implements: Vec<(Ident, Vec<TypeExpr>)>,
    pub is_abstract: bool,
    pub fields: Vec<FieldDecl>,
    pub methods: Vec<MethodDecl>,
    pub ctor: Option<CtorDecl>,
    /// `static { ... }` blocks, each with the number of fields declared
    /// before it (static initialization runs in declaration order).
    pub static_blocks: Vec<(usize, Block)>,
    pub exported: bool,
    /// For a class declared inside a function: the names it refers to that
    /// it does not declare itself (variables it may capture).
    pub captures: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDecl {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    pub init: Option<Expr>,
    pub is_static: bool,
    pub readonly: bool,
    /// `x?: T`: the field may be left `null`.
    pub optional: bool,
    /// `x!: T` (or `declare x: T`): not checked for initialization.
    pub definite: bool,
    pub access: Access,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MethodDecl {
    pub name: Ident,
    /// Non-empty for generic methods.
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    /// Overload signatures written before the method implementation.
    pub overloads: Vec<OverloadSig>,
    /// `None` for abstract methods.
    pub body: Option<Block>,
    pub is_static: bool,
    pub access: Access,
    /// `*m()`: `ret` is `Generator<T>`.
    pub generator: bool,
    /// `async m()`: `ret` is `Promise<T>`.
    pub is_async: bool,
    /// The decorator expressions (`@d(...)`), in source order. Only the
    /// prelude's `@operator(...)` is accepted (checked by the checker).
    pub decorators: Vec<Expr>,
    pub span: Span,
}

/// A constructor parameter; `property` is set for parameter properties
/// such as `constructor(public x: number)`.
#[derive(Debug, Clone, PartialEq)]
pub struct CtorParam {
    pub param: Param,
    pub property: Option<(Access, bool)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CtorDecl {
    pub params: Vec<CtorParam>,
    /// Overload signatures written before the constructor implementation.
    pub overloads: Vec<OverloadSig>,
    pub body: Block,
    pub access: Access,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: Option<TypeExpr>,
    /// `x?: T`: the argument may be omitted (it is then `undefined`).
    pub optional: bool,
    /// `x = value`: the value used when the argument is omitted.
    pub default: Option<Expr>,
    /// `...xs: T[]`: receives the remaining arguments as an array.
    pub rest: bool,
    /// A destructured parameter (its name is then internal).
    pub pattern: Option<Pattern>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeExpr {
    /// A named type: keywords (`number`, `boolean`, ...) are lowered to
    /// their names as well.
    Named(Ident),
    /// `T[]`
    Array(Box<TypeExpr>, Span),
    /// `readonly T[]` (the element type)
    ReadonlyArray(Box<TypeExpr>, Span),
    /// `Name<A, B>`
    Generic {
        name: Ident,
        args: Vec<TypeExpr>,
        span: Span,
    },
    /// `{ x: number; f(a: i32): void }`
    Object(Vec<MemberSig>, Span),
    /// `A | B`
    Union(Vec<TypeExpr>, Span),
    /// `A & B`.
    Intersection(Vec<TypeExpr>, Span),
    /// `(a: A, b: B) => R` or `<T>(a: T) => R` (optional parameters have type
    /// `T | undefined`; with `rest`, the last parameter is a rest parameter).
    Func {
        type_params: Vec<TypeParam>,
        params: Vec<TypeExpr>,
        rest: bool,
        ret: Box<TypeExpr>,
        span: Span,
    },
    /// `"a"`, `1`, `true` (literal types).
    Literal(LitType, Span),
    /// A type already resolved by the checker (a `Ty` handle), in code the
    /// checker generates.
    Internal(u32, Span),
    /// `[abstract] new (...params) => ret`
    Ctor {
        params: Vec<TypeExpr>,
        ret: Box<TypeExpr>,
        rest: bool,
        is_abstract: bool,
        span: Span,
    },
    /// `[A, B?, ...C]`
    Tuple(Vec<TupleElem>, Span),
    /// `keyof T`
    KeyOf(Box<TypeExpr>, Span),
    /// `typeof name` (a dotted name).
    TypeOf(Ident),
    /// `typeof name<A, B>` (TS 4.7 instantiation type query).
    TypeOfGeneric {
        name: Ident,
        args: Vec<TypeExpr>,
        span: Span,
    },
    /// `T[K]`
    Index {
        object: Box<TypeExpr>,
        index: Box<TypeExpr>,
        span: Span,
    },
    /// `C extends E ? T : F`
    Conditional {
        check: Box<TypeExpr>,
        extends: Box<TypeExpr>,
        then: Box<TypeExpr>,
        else_: Box<TypeExpr>,
        span: Span,
    },
    /// `{ [K in Keys as NewKey]: V }`, with `?` (`Some(true)`), `-?`
    /// (`Some(false)`) and `readonly` / `-readonly` modifiers.
    Mapped {
        param: Ident,
        keys: Box<TypeExpr>,
        as_name: Option<Box<TypeExpr>>,
        value: Box<TypeExpr>,
        optional: Option<bool>,
        span: Span,
    },
    /// `` `prefix_${T}_suffix` ``
    TemplateLiteral {
        quasis: Vec<String>,
        types: Vec<TypeExpr>,
        span: Span,
    },
    /// `infer U` or `infer U extends C` inside a conditional type's `extends`.
    Infer {
        name: Ident,
        constraint: Option<Box<TypeExpr>>,
        span: Span,
    },
    /// `x is T`, `asserts x is T`, or `asserts cond` return type predicate.
    Predicate(Box<TypePredicate>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypePredicate {
    /// Parameter name (or `"this"`).
    pub param: Ident,
    /// `None` for `asserts cond`.
    pub ty: Option<TypeExpr>,
    pub asserts: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TupleElem {
    Required(TypeExpr),
    Optional(TypeExpr),
    Rest(TypeExpr),
}

impl TupleElem {
    pub fn ty(&self) -> &TypeExpr {
        match self {
            TupleElem::Required(t) | TupleElem::Optional(t) | TupleElem::Rest(t) => t,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LitType {
    Str(String),
    Num(f64),
    Bool(bool),
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named(id) => id.span,
            TypeExpr::TypeOf(id) => id.span,
            TypeExpr::TypeOfGeneric { span, .. }
            | TypeExpr::Literal(_, span)
            | TypeExpr::Internal(_, span)
            | TypeExpr::Tuple(_, span)
            | TypeExpr::KeyOf(_, span)
            | TypeExpr::Index { span, .. }
            | TypeExpr::Conditional { span, .. }
            | TypeExpr::Mapped { span, .. }
            | TypeExpr::TemplateLiteral { span, .. }
            | TypeExpr::Infer { span, .. } => *span,
            TypeExpr::Predicate(p) => p.span,
            TypeExpr::Array(_, span)
            | TypeExpr::ReadonlyArray(_, span)
            | TypeExpr::Generic { span, .. }
            | TypeExpr::Object(_, span)
            | TypeExpr::Func { span, .. }
            | TypeExpr::Ctor { span, .. }
            | TypeExpr::Union(_, span)
            | TypeExpr::Intersection(_, span) => *span,
        }
    }
}

/// The statements of a block, shared by the clones of what they are in (the
/// checker clones a generic class or function for each instance): changing
/// them copies them first.
#[derive(Clone, PartialEq, Default)]
pub struct Stmts(std::sync::Arc<Vec<Stmt>>);

impl std::fmt::Debug for Stmts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl From<Vec<Stmt>> for Stmts {
    fn from(stmts: Vec<Stmt>) -> Self {
        Self(stmts.into())
    }
}

impl std::ops::Deref for Stmts {
    type Target = Vec<Stmt>;
    fn deref(&self) -> &Vec<Stmt> {
        &self.0
    }
}

impl std::ops::DerefMut for Stmts {
    fn deref_mut(&mut self) -> &mut Vec<Stmt> {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

impl IntoIterator for Stmts {
    type Item = Stmt;
    type IntoIter = std::vec::IntoIter<Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        std::sync::Arc::unwrap_or_clone(self.0).into_iter()
    }
}

impl<'a> IntoIterator for &'a Stmts {
    type Item = &'a Stmt;
    type IntoIter = std::slice::Iter<'a, Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a mut Stmts {
    type Item = &'a mut Stmt;
    type IntoIter = std::slice::IterMut<'a, Stmt>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Stmts,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetKind {
    Let,
    Const,
    /// `var`: scoped to the function (or module), like `let` otherwise.
    Var,
}

/// A destructuring pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    /// A name being declared, or (in an assignment) any assignable
    /// expression.
    Target(Expr),
    /// `[a, , b = 1, ...rest]` (`None` for a hole).
    Array {
        elems: Vec<Option<PatElem>>,
        rest: Option<Box<Pattern>>,
        span: Span,
    },
    /// `{ a, b: renamed, c = 1, ...rest }`
    Object {
        props: Vec<(Ident, PatElem)>,
        rest: Option<Box<Pattern>>,
        span: Span,
    },
}

/// An element of a pattern and its default value.
#[derive(Debug, Clone, PartialEq)]
pub struct PatElem {
    pub pattern: Pattern,
    pub default: Option<Expr>,
}

/// A clause of a `switch` statement (`test` is `None` for `default`).
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchCase {
    pub test: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let {
        kind: LetKind,
        name: Ident,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
    },
    Expr(Expr),
    Return(Option<Expr>),
    If {
        cond: Expr,
        then: Box<Stmt>,
        else_: Option<Box<Stmt>>,
    },
    While {
        cond: Expr,
        body: Box<Stmt>,
    },
    DoWhile {
        body: Box<Stmt>,
        cond: Expr,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        update: Option<Expr>,
        body: Box<Stmt>,
    },
    Break(Option<Ident>),
    Continue(Option<Ident>),
    Block(Block),
    Labeled {
        label: Ident,
        body: Box<Stmt>,
    },
    /// A function declared inside a block or function.
    Function(FnDecl),
    /// A class declared inside a block or function: it is a module item
    /// named `qualified`, visible here as `name`.
    LocalClass {
        name: Ident,
        qualified: String,
        /// The names the class refers to (see `ClassDecl::captures`).
        uses: Vec<String>,
        /// Outer names assigned inside the class (boxed in the enclosing fn).
        assigns: Vec<String>,
    },
    /// A generic function or generic arrow function declared inside a block
    /// or function: hoisted to a module item named `qualified`, visible here
    /// as `name`.
    LocalGenericFn {
        name: Ident,
        qualified: String,
    },
    /// A type alias declared inside a block or function: hoisted to a module
    /// item named `qualified`, visible here as `name`.
    LocalType {
        name: Ident,
        qualified: String,
    },
    Throw(Expr),
    Try {
        body: Block,
        catch: Option<CatchClause>,
        finally: Option<Block>,
    },
    /// `const [a, b] = value` / `const { a, b } = value`
    LetPattern {
        kind: LetKind,
        pattern: Pattern,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    /// `using x = init` or `await using x = init` (TS 5.2 explicit resource
    /// management).
    Using {
        name: Ident,
        ty: Option<TypeExpr>,
        init: Expr,
        is_async: bool,
    },
    /// `switch (disc) { case ...: ... }`
    Switch {
        disc: Expr,
        cases: Vec<SwitchCase>,
    },
    /// `for (const name in object) body`
    ForIn {
        kind: LetKind,
        name: Ident,
        object: Expr,
        body: Box<Stmt>,
    },
    /// `for [await] (const name of iterable) body`
    ForOf {
        kind: LetKind,
        name: Ident,
        iterable: Expr,
        body: Box<Stmt>,
        is_await: bool,
    },
    Empty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

/// An entry in an object literal that contains computed property keys.
#[derive(Debug, Clone, PartialEq)]
pub enum ObjEntry {
    Named(Ident, Expr),
    Computed(Expr, Expr),
    Spread(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Plus,
    Not,
    BitNot,
    TypeOf,
    /// `delete obj.p`
    Delete,
    /// `void expr`: evaluates it, the value is `undefined`.
    Void,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Exp,
    Shl,
    Shr,
    UShr,
    BitAnd,
    BitOr,
    BitXor,
    /// `===`
    Eq,
    /// `!==`
    Ne,
    /// `==`: the same as `===` except that `null` and `undefined` are
    /// equal to each other (no other conversions, design doc 3.4).
    LooseEq,
    /// `!=`
    LooseNe,
    Lt,
    Le,
    Gt,
    Ge,
    /// `key in dict`
    In,
}

impl BinaryOp {
    pub fn is_comparison(self) -> bool {
        self.is_equality()
            || matches!(
                self,
                BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge
            )
    }

    /// `===`, `!==`, `==` or `!=`.
    pub fn is_equality(self) -> bool {
        matches!(
            self,
            BinaryOp::Eq | BinaryOp::Ne | BinaryOp::LooseEq | BinaryOp::LooseNe
        )
    }

    /// `===` for `==`, `!==` for `!=`, otherwise the operator itself.
    pub fn strict(self) -> BinaryOp {
        match self {
            BinaryOp::LooseEq => BinaryOp::Eq,
            BinaryOp::LooseNe => BinaryOp::Ne,
            op => op,
        }
    }

    pub fn is_bitwise(self) -> bool {
        matches!(
            self,
            BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::UShr
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Exp => "**",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::UShr => ">>>",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::Eq => "===",
            BinaryOp::Ne => "!==",
            BinaryOp::LooseEq => "==",
            BinaryOp::LooseNe => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
            BinaryOp::In => "in",
        }
    }
}

/// The operator of a compound assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Binary(BinaryOp),
    /// `target ||= value` where reading `target` has effects (a call in it),
    /// so it is not `target = target || value`.
    Logical(LogicalOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
    /// `??`
    Coalesce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOp {
    Inc,
    Dec,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// `[a, b] = value` / `({ a, b } = value)`: the value is that of
    /// `value`.
    AssignPattern {
        pattern: Box<Pattern>,
        value: Box<Expr>,
    },
    /// `a, b, c`: evaluates all, the value of the last.
    Comma(Vec<Expr>),
    /// `...expr` in arguments (and array literals).
    Spread(Box<Expr>),
    /// `f<T>`: a generic function with explicit type arguments, as a value.
    Instantiation {
        expr: Box<Expr>,
        type_args: Vec<TypeExpr>,
    },
    /// `expr as T` (and `<T>expr`).
    As {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    /// `class [Name] { ... }` in expression position (returns the class value).
    ClassExpr {
        qualified: String,
        uses: Vec<String>,
        assigns: Vec<String>,
    },
    /// `expr satisfies T`
    Satisfies {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    /// `expr as const`
    ConstAssert(Box<Expr>),
    /// A JSX element or fragment: the call of the component with its props
    /// (or the array of a fragment's children), whose value is converted to
    /// the JSX element type given (`JSX.Element`). (What the default JSX
    /// transform makes of a [`ExprKind::JsxElement`].)
    Jsx(Box<Expr>, TypeExpr),
    /// A JSX element or fragment as written. A [`crate::SyntaxTransform`]
    /// of the embedder may compile it; the ones left become
    /// [`ExprKind::Jsx`] (tsc's rules for function components).
    JsxElement(Box<JsxElement>),
    /// `await promise`
    Await(Box<Expr>),
    /// `123n`: the value in decimal.
    BigInt(String),
    /// `yield value` / `yield* values` (only as a statement).
    Yield {
        arg: Option<Box<Expr>>,
        delegate: bool,
    },
    /// A numeric literal. `is_int` is true when it was written without a
    /// fraction or exponent, so it may take an integer type from context.
    Number {
        value: f64,
        is_int: bool,
    },
    Bool(bool),
    Str(String),
    Template {
        quasis: Vec<String>,
        exprs: Vec<Expr>,
    },
    Ident(Ident),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Logical {
        op: LogicalOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `target = value` (`op` is `None`) or a compound assignment such as
    /// `target += value`.
    Assign {
        op: Option<AssignOp>,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Update {
        op: UpdateOp,
        prefix: bool,
        target: Box<Expr>,
    },
    Call {
        /// `f?.(...)` / `obj?.m(...)` (on the callee's object for methods).
        optional: bool,
        callee: Box<Expr>,
        /// Explicit type arguments: `f<number>(x)`.
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        else_: Box<Expr>,
    },
    /// `object.property`, or `object?.property` when `optional`.
    Member {
        object: Box<Expr>,
        property: Ident,
        optional: bool,
    },
    /// `object[index]`, or `object?.[index]` when `optional`.
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
        optional: bool,
    },
    /// `null` (`undefined` is an identifier).
    Null,
    /// `expr!`
    NonNull(Box<Expr>),
    /// An optional chain: member accesses, calls and `!` containing `?.`.
    /// A `?.` whose object is `null` or `undefined` makes the whole chain
    /// `undefined`, not just its own link (`a?.b.c`).
    Chain(Box<Expr>),
    /// `[a, b, c]`
    Array(Vec<Expr>),
    /// `{ a: 1, b }`
    Object(Vec<(Ident, Expr)>),
    /// `{ [keyExpr]: val, a: 1, ...other }` (object literal with computed keys)
    ObjectComputed(Vec<ObjEntry>),
    /// `{ [P in keyof x as N]: e }`: a value-level mapped expression.
    Mapped {
        param: Ident,
        source: Box<Expr>,
        as_name: Option<TypeExpr>,
        value: Box<Expr>,
    },
    This,
    /// `super`, as the callee of `super(...)` or the object of
    /// `super.method(...)`.
    Super,
    /// `new Class(args)` (dotted name callee; may also resolve to a local
    /// variable holding a class value).
    New {
        class: Ident,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    /// `new expr(args)` where `expr` is an arbitrary expression evaluating
    /// to a class / constructor value.
    NewExpr {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: Vec<Expr>,
    },
    /// `expr instanceof Class`
    InstanceOf {
        expr: Box<Expr>,
        class: Ident,
    },
    /// `expr instanceof rhs` where `rhs` is an arbitrary expression
    /// evaluating to a class / constructor value.
    InstanceOfExpr {
        expr: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// An arrow function or function expression.
    Lambda(Box<Lambda>),
}

/// A JSX element (`<C a={x}>...</C>`) or fragment (`<>...</>`).
#[derive(Debug, Clone, PartialEq)]
pub struct JsxElement {
    /// The tag; `None` for a fragment.
    pub name: Option<JsxName>,
    /// `<C<T> ...>`
    pub type_args: Vec<TypeExpr>,
    pub attrs: Vec<JsxAttr>,
    pub children: Vec<JsxChild>,
    /// The JSX element type (`JSX.Element` of the JSX import source's
    /// `jsx-runtime` module, else the global `JSX` namespace's).
    pub elem_ty: TypeExpr,
    pub span: Span,
}

/// The tag of a JSX element.
#[derive(Debug, Clone, PartialEq)]
pub enum JsxName {
    /// `<C>` or `<div>` (lower-case: an intrinsic element).
    Ident(Ident),
    /// `<ns.C>`, `<this.C>`: the expression naming the component.
    Member(Box<Expr>),
    /// `<this>`
    This(Span),
    /// `<svg:rect>`, as `svg:rect`.
    Namespaced(Ident),
}

/// An attribute of a JSX element.
#[derive(Debug, Clone, PartialEq)]
pub enum JsxAttr {
    /// `a={x}`, `a="s"` (a string), `a=<E />`, or `a` (`value` is `None`,
    /// meaning `true`). A namespaced name is written `ns:a`.
    Named {
        name: Ident,
        value: Option<Expr>,
        span: Span,
    },
    /// `{...props}`
    Spread(Expr),
}

/// A child of a JSX element or fragment.
#[derive(Debug, Clone, PartialEq)]
pub enum JsxChild {
    /// Text as written (entities not decoded, whitespace kept; see
    /// [`crate::jsx_text`] for its value).
    Text { raw: String, span: Span },
    /// `{expr}` (empty ones are left out), or a nested element or
    /// fragment ([`ExprKind::JsxElement`]).
    Expr(Expr),
    /// `{...items}`
    Spread(Expr),
}

/// `catch (param: Type) { body }`
#[derive(Debug, Clone, PartialEq)]
pub struct CatchClause {
    /// The variable and its optional type annotation.
    pub param: Option<(Ident, Option<TypeExpr>)>,
    pub body: Block,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lambda {
    /// The name of a named function expression (usable for recursion).
    pub name: Option<Ident>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub body: LambdaBody,
    /// Arrow functions use the `this` of the enclosing code.
    pub is_arrow: bool,
    pub is_async: bool,
    pub is_generator: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LambdaBody {
    Expr(Box<Expr>),
    Block(Block),
}
