//! Typed high-level IR.
//!
//! Produced by the type checker (`tsl-types`): names are resolved, every
//! expression carries its [`Ty`], implicit conversions are explicit
//! ([`ExprKind::Convert`]) and compound operators are desugared.

mod ty;

use tsl_diagnostics::Span;
pub use ty::{Ty, TyKind};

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

/// The signature of a function provided by the Rust host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

/// A whole checked module.
#[derive(Debug, Clone)]
pub struct Program {
    pub funcs: Vec<Function>,
    pub globals: Vec<Global>,
    /// Runs the module's top-level statements.
    pub init: FuncId,
    pub exports: Vec<Export>,
    pub hosts: Vec<HostSig>,
}

impl Program {
    pub fn func(&self, id: FuncId) -> &Function {
        &self.funcs[id.0 as usize]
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
    pub params: Vec<LocalId>,
    pub ret: Ty,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
    pub span: Span,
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
    /// The byte at `index` of a `string` (a `u8`). `index` is an `i32` or
    /// a `number`; a non-integer or out-of-range index is a `RangeError`.
    StrByte {
        string: Box<Expr>,
        index: Box<Expr>,
    },
}
