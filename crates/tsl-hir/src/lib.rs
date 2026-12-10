//! Typed high-level IR.
//!
//! Produced by the type checker (`tsl-types`): names are resolved, every
//! expression carries its [`Ty`], implicit conversions are explicit
//! ([`ExprKind::Convert`]) and compound operators are desugared.

mod ty;

use tsl_diagnostics::Span;
pub use ty::{ClassUid, Ty, TyKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FuncId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlobalId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HostFnId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LabelId(pub u32);

/// Index of an interface-like type in [`Program::ifaces`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IfaceId(pub u32);

/// An interface-like type (declared interface or object type) that is
/// accessed dynamically somewhere in the program.
#[derive(Debug, Clone)]
pub struct Iface {
    pub ty: Ty,
    pub fields: Vec<Field>,
    pub methods: Vec<String>,
}

/// How objects of `class` implement `iface`: the class field index of
/// each interface field and the implementation of each method.
#[derive(Debug, Clone)]
pub struct ITable {
    pub class: ClassId,
    pub iface: IfaceId,
    pub fields: Vec<u32>,
    pub methods: Vec<FuncId>,
}

/// Index of a class in [`Program::classes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClassId(pub u32);

/// A class. Fields and virtual-method slots of the parent come first, so
/// a field index or slot is valid for every subclass.
#[derive(Debug, Clone)]
pub struct Class {
    pub name: String,
    pub ty: Ty,
    pub parent: Option<ClassId>,
    pub fields: Vec<Field>,
    /// Implementation of each virtual-method slot.
    pub vtable: Vec<FuncId>,
    pub is_abstract: bool,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub ty: Ty,
}

/// The signature of a function provided by the Rust host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSig {
    /// The module that provides the function (imported with `import`), or
    /// `None` for a global function.
    pub module: Option<String>,
    pub name: String,
    pub kind: HostKind,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

/// What a host entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostKind {
    /// A function.
    #[default]
    Function,
    /// A function whose result arrives later (design doc 5.6): TypeScript
    /// sees it returning `Promise<ret>`; it is called with two more
    /// arguments, the callbacks that fulfill (with a `ret`, `null` for
    /// `void`) and reject (with a message) that promise.
    AsyncFunction,
    /// A host class (design doc 6.4): an entry that is never called; its
    /// `ret` is the class type.
    Class,
    /// Creates an object of the host class at this host index (`new C()`);
    /// returns the class type.
    Constructor(u32),
    /// A method of the host class at this host index; the first parameter
    /// is the object.
    Method(u32),
}

/// A whole checked module.
#[derive(Debug, Clone)]
pub struct Program {
    pub funcs: Vec<Function>,
    pub classes: Vec<Class>,
    pub ifaces: Vec<Iface>,
    pub itables: Vec<ITable>,
    pub globals: Vec<Global>,
    /// Runs the module's top-level statements.
    pub init: FuncId,
    pub exports: Vec<Export>,
    pub hosts: Vec<HostSig>,
    pub errors: Option<ErrorClasses>,
}

impl Program {
    pub fn func(&self, id: FuncId) -> &Function {
        &self.funcs[id.0 as usize]
    }

    pub fn class(&self, id: ClassId) -> &Class {
        &self.classes[id.0 as usize]
    }

    /// The class of a class type.
    pub fn class_of(&self, ty: Ty) -> Option<ClassId> {
        let uid = ty.class()?;
        self.classes
            .iter()
            .position(|c| c.ty.class() == Some(uid))
            .map(|i| ClassId(i as u32))
    }
}

#[derive(Debug, Clone)]
pub struct Export {
    pub name: String,
    pub func: FuncId,
}

#[derive(Debug, Clone)]
pub struct Global {
    pub name: String,
    pub ty: Ty,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    /// For closures, `params[0]` is the closure object itself, which holds
    /// the captured values (see `captures`).
    pub params: Vec<LocalId>,
    pub ret: Ty,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
    pub span: Span,
    /// `Some` for closures: what the closure object captures.
    pub captures: Option<Vec<Capture>>,
}

/// A value captured by a closure: a copy of an immutable variable, or the
/// box of a mutable one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capture {
    pub ty: Ty,
    pub boxed: bool,
}

impl Function {
    pub fn param_types(&self) -> impl Iterator<Item = Ty> + '_ {
        self.params.iter().map(|p| self.locals[p.0 as usize].ty)
    }
}

#[derive(Debug, Clone)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    /// Captured by a closure and assigned somewhere: stored in a heap box
    /// shared with the closures.
    pub boxed: bool,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        local: LocalId,
        init: Expr,
    },
    /// A top-level `let`/`const` of the module.
    InitGlobal {
        global: GlobalId,
        init: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    If {
        cond: Expr,
        then: Vec<Stmt>,
        else_: Vec<Stmt>,
    },
    /// Every loop form. `pre_cond` is tested before each iteration,
    /// `post_cond` after it (do-while); `update` runs after the body and
    /// on `continue`.
    Loop {
        label: LabelId,
        pre_cond: Option<Expr>,
        body: Vec<Stmt>,
        update: Option<Expr>,
        post_cond: Option<Expr>,
    },
    /// A labeled block that is not a loop; `break label` leaves it.
    Labeled {
        label: LabelId,
        body: Vec<Stmt>,
    },
    Break(LabelId),
    Continue(LabelId),
    Block(Vec<Stmt>),
    /// Throws an `Error` object.
    Throw(Expr),
    Try {
        body: Vec<Stmt>,
        /// The catch clause: the local receiving the error (if named) and
        /// the body.
        catch: Option<(Option<LocalId>, Vec<Stmt>)>,
        /// Runs whenever the statement is left: normally, by `return`,
        /// `break`, `continue`, or by an exception (which is then thrown
        /// again).
        finally: Option<Vec<Stmt>>,
    },
}

/// The built-in error classes (from the prelude).
#[derive(Debug, Clone, Copy)]
pub struct ErrorClasses {
    pub error: ClassId,
    pub type_error: ClassId,
    pub range_error: ClassId,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Const {
    F64(f64),
    F32(f32),
    I32(i32),
    I64(i64),
    U8(u8),
    Bool(bool),
    Str(String),
    Null,
}

/// A runtime type test on a union value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeTest {
    Null,
    /// A (boxed) value of a primitive type: numbers and booleans.
    Prim(Ty),
    Str,
    Array,
    Function,
    /// An instance of the class or a subclass.
    Class(ClassId),
    /// Any object that is not a string, array or function (`typeof` is
    /// "object").
    Object,
}

/// Something that can be read and assigned.
#[derive(Debug, Clone)]
pub enum Place {
    Local(LocalId),
    Global(GlobalId),
    /// `array[index]`; `index` is an `i32` or a `number` (which must hold
    /// an integer). Reading out of bounds is a `RangeError`; writing at
    /// `index == length` appends.
    Elem {
        array: Box<Expr>,
        index: Box<Expr>,
    },
    /// Field `field` (an index into [`Class::fields`]) of an object of
    /// class `class` or a subclass.
    Field {
        object: Box<Expr>,
        class: ClassId,
        field: u32,
    },
    /// Field `member` of interface `iface`, found through the itable of
    /// the object's class.
    IfaceField {
        object: Box<Expr>,
        iface: IfaceId,
        member: u32,
    },
    /// Inside a closure: captured value `index` (read only).
    Capture(u32),
    /// Inside a closure: the variable in captured box `index`.
    CaptureBox(u32),
}

/// The operator of a compound assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundOp {
    Arith(BinOp),
    /// `s += x` on a string (the value is already a string).
    Concat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    /// Logical not on a `boolean`.
    Not,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Shl,
    Shr,
    UShr,
    BitAnd,
    BitOr,
    BitXor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Const(Const),
    Load(Place),
    /// Arithmetic / bitwise operation; both operands have the expression's
    /// type.
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    /// Comparison of two operands of the same type; the result is boolean.
    Compare {
        op: CmpOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// Short-circuit `&&` / `||`; operands are `boolean`.
    Logical {
        and: bool,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// Converts `expr` to the expression's type: numeric conversions,
    /// formatting to `string`, parsing a `string` to `number` and
    /// truthiness (to `boolean`).
    Convert(Box<Expr>),
    /// Concatenation of `string` operands.
    Concat(Vec<Expr>),
    Assign {
        place: Place,
        value: Box<Expr>,
    },
    /// `place op= value`; the place is evaluated once. `value` already has
    /// the place's type (or `string` for [`CompoundOp::Concat`]).
    CompoundAssign {
        place: Place,
        op: CompoundOp,
        value: Box<Expr>,
    },
    /// `++x`, `x--`, ... on a numeric place.
    Update {
        place: Place,
        increment: bool,
        prefix: bool,
    },
    Call {
        func: FuncId,
        args: Vec<Expr>,
    },
    CallHost {
        host: HostFnId,
        args: Vec<Expr>,
    },
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        else_: Box<Expr>,
    },
    /// Byte length of a `string` (an `i32`).
    StrLen(Box<Expr>),
    /// The code point starting at byte `index` of a `string`, as a
    /// `string` (used by `for...of` over strings).
    StrCharAt {
        string: Box<Expr>,
        index: Box<Expr>,
    },
    /// The UTF-8 length in bytes of the code point starting at `index`.
    StrCharLen {
        string: Box<Expr>,
        index: Box<Expr>,
    },
    /// An array literal; the expression's type is the array type.
    ArrayLit(Vec<Expr>),
    /// Length of an array (an `i32`).
    ArrayLen(Box<Expr>),
    /// `array.push(values...)`, returns the new length (`i32`).
    ArrayPush {
        array: Box<Expr>,
        values: Vec<Expr>,
    },
    /// `array.pop()`; popping an empty array is a `RangeError`.
    ArrayPop(Box<Expr>),
    /// Allocates an object of `class` and runs constructor `ctor` on it
    /// (`ctor` takes the object as its first argument).
    New {
        class: ClassId,
        ctor: FuncId,
        args: Vec<Expr>,
    },
    /// Calls the implementation of virtual-method `slot` for the class of
    /// `args[0]` (the receiver).
    CallVirtual {
        slot: u32,
        args: Vec<Expr>,
    },
    /// Whether the object is an instance of `class` or a subclass.
    InstanceOf {
        expr: Box<Expr>,
        class: ClassId,
    },
    /// Calls method `method` of interface `iface` on `args[0]`.
    CallIface {
        iface: IfaceId,
        method: u32,
        args: Vec<Expr>,
    },
    /// Creates a closure of `func` holding `captures` (values, or boxes
    /// for boxed captures; see [`Function::captures`]).
    Closure {
        func: FuncId,
        captures: Vec<Expr>,
    },
    /// The box of a boxed local (to capture it).
    BoxOf(LocalId),
    /// Inside a closure: captured box `index` itself (to capture it again).
    CaptureBoxOf(u32),
    /// Calls a function value.
    CallClosure {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// Converts a value of a primitive type (the operand's type) to a
    /// union containing it (by boxing).
    BoxValue(Box<Expr>),
    /// Converts a union value known to hold the expression's primitive
    /// type back to that type.
    UnboxValue(Box<Expr>),
    /// Converts an `any` value to the expression's type, checking at run
    /// time (numbers convert between numeric types); fails with a
    /// `TypeError`.
    CheckedCast(Box<Expr>),
    /// `object.name` on an `any` value (`null` when there is no such
    /// property).
    DynGet {
        object: Box<Expr>,
        name: String,
    },
    /// `+` on `any` values: numeric addition or string concatenation.
    DynAdd(Box<Expr>, Box<Expr>),
    /// Calls an `any` value (`name: None`) or its method `name`; the
    /// arguments are `any`, the result is `any`.
    DynCall {
        callee: Box<Expr>,
        name: Option<String>,
        args: Vec<Expr>,
    },
    /// `object.name = value` on an `any` object; the value is `any`.
    DynSet {
        object: Box<Expr>,
        name: String,
        value: Box<Expr>,
    },
    /// An object literal in an `any` context: a dynamic object whose
    /// properties can be added and deleted.
    DynObject(Vec<(String, Expr)>),
    /// `delete object.name` on an `any` object (`true`).
    DynDelete {
        object: Box<Expr>,
        name: String,
    },
    /// The thrown value as an error object: an `Error` instance as it is,
    /// any other value (an `any` value) wrapped in an `Error` whose message
    /// is its string form.
    ToError(Box<Expr>),
    /// A dictionary with these entries (values of the value type).
    DictNew(Vec<(String, Expr)>),
    /// `dict[key]`: the value, or `null` when there is no such key (the
    /// expression's type is `T | null`).
    DictGet {
        dict: Box<Expr>,
        key: Box<Expr>,
    },
    /// `dict[key] = value`; the value of the expression is `value`.
    DictSet {
        dict: Box<Expr>,
        key: Box<Expr>,
        value: Box<Expr>,
    },
    /// `delete dict[key]` (`true`).
    DictDelete {
        dict: Box<Expr>,
        key: Box<Expr>,
    },
    /// `key in dict`
    DictHas {
        dict: Box<Expr>,
        key: Box<Expr>,
    },
    /// `Object.keys(dict)`: the keys in insertion order.
    DictKeys(Box<Expr>),
    /// `object[index]` on `any` values (the result is `any`).
    DynIndex {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    /// `object[index] = value` on `any` values.
    DynSetIndex {
        object: Box<Expr>,
        index: Box<Expr>,
        value: Box<Expr>,
    },
    /// Tests the runtime type of a union value.
    TypeTest {
        expr: Box<Expr>,
        test: TypeTest,
    },
    /// `typeof expr` as a string.
    TypeOf(Box<Expr>),
    /// `===` / `!==` on unions: equal when the values have the same type
    /// and value (strings by content, objects by identity).
    ValueEq {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        equal: bool,
    },
    /// `expr!`: fails with a `TypeError` when the value is null.
    NonNull(Box<Expr>),
    /// Runs the statements, then evaluates `value`.
    Seq {
        stmts: Vec<Stmt>,
        value: Box<Expr>,
    },
    /// An object literal: a new object of (anonymous) class `class`; the
    /// values, with their class field index, in source order.
    ObjectLit {
        class: ClassId,
        fields: Vec<(u32, Expr)>,
    },
    /// The byte at `index` of a `string` (a `u8`). `index` is an `i32` or
    /// a `number`; a non-integer or out-of-range index is a `RangeError`.
    StrByte {
        string: Box<Expr>,
        index: Box<Expr>,
    },
}
