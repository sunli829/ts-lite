//! Typed high-level IR.
//!
//! Produced by the type checker (`tsl-types`): names are resolved, every
//! expression carries its [`Ty`], implicit conversions are explicit
//! ([`ExprKind::Convert`]) and compound operators are desugared.

mod ty;

use tsl_diagnostics::Span;
pub use ty::{ClassUid, Lit, Ty, TyKind, TypeTable};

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
    /// By method: its parameter types (without `this`), its return type and
    /// whether its last parameter is a rest parameter, for values without
    /// an itable (members reached by name).
    pub method_sigs: Vec<(Vec<Ty>, Ty, bool)>,
    /// Values whose class has no itable for it may be used through it
    /// (an `as` gave an object the type without all of its members,
    /// design doc 11.17): its members are then reached by name, and a
    /// single implementing class does not make its calls direct.
    pub open: bool,
    /// By field: for a field of a function type (which cannot be checked
    /// at run time), the classes whose own field of its name has a type
    /// that fits it; read by name, the field's value is taken from objects
    /// of these classes only (others must hold `undefined` or `null`).
    pub field_classes: Vec<Option<Vec<u32>>>,
    /// The same by method, for getters (`get#x`) of function types.
    pub getter_classes: Vec<Option<Vec<u32>>>,
    /// By field, for those of `field_classes`: a function `(v: any) =>
    /// T` making a value read from an object of another class (a dynamic
    /// one) a function of the field's type `T` (its arguments and result
    /// converted when called), when the interface is open.
    pub field_adapters: Vec<Option<FuncId>>,
    /// The same by method, for getters.
    pub getter_adapters: Vec<Option<FuncId>>,
}

/// How values of `class` implement `iface`: the class field index of
/// each interface field ([`ABSENT_FIELD`] for an optional property the
/// class does not have, read and written by name) and the implementation
/// of each method.
#[derive(Debug, Clone)]
pub struct ITable {
    pub class: Implementor,
    pub iface: IfaceId,
    pub fields: Vec<u32>,
    pub methods: Vec<FuncId>,
}

/// In [`ITable::fields`]: a property the class does not have.
pub const ABSENT_FIELD: u32 = u32::MAX;

/// The type of the values an [`ITable`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Implementor {
    Class(ClassId),
    /// A built-in type (`string` or an array type) whose methods are
    /// functions given to its prototype; it has no fields.
    Builtin(Ty),
}

/// Index of a class in [`Program::classes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClassId(pub u32);

/// A static type described for the runtime library ([`Program::types`]):
/// the result of the type-reflection primitive ([`Prim::TypeOf`]), read by
/// functions such as `JSON.parse<T>`. Children are indices into
/// [`Program::types`].
#[derive(Debug, Clone, PartialEq)]
pub enum TypeDesc {
    /// `unknown`.
    Unknown,
    /// A number type, `boolean` or `string`.
    Value(Ty),
    /// String literal types (`"a" | "b"`): a string, one of these.
    StrIn(Vec<String>),
    /// `inner`, or `null` / `undefined` where allowed (a union value).
    OrNullish {
        inner: u32,
        null: bool,
        undefined: bool,
    },
    /// An array with elements of type `elem_ty`.
    Array { elem: u32, elem_ty: Ty },
    /// `Record<string, T>`: a dictionary with values of type `value_ty`.
    Dict { value: u32, value_ty: Ty },
    /// A union of non-nullish members (a union value: primitives boxed);
    /// a JSON value is read as the first member of its kind.
    Union(Vec<u32>),
    /// An object type or interface without methods: objects of the
    /// (anonymous) class `class`, with these properties.
    Object {
        class: ClassId,
        fields: Vec<(String, u32)>,
    },
    /// Another type (not described yet): its name, and why.
    Other { name: String, why: String },
}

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
    pub kind: ClassKind,
}

/// What the runtime treats instances of a class as (for `typeof`,
/// inspection, JSON and dynamic property access). The compiler sets it by
/// how it synthesized the class and by the identity of prelude classes, so
/// the runtime never looks at class names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ClassKind {
    /// A class declared in TypeScript.
    #[default]
    Plain,
    /// The object of a class used as a value (`typeof C`).
    ClassValue,
    /// A tuple type `[A, B]` (fields `0`, `1`, ...).
    Tuple,
    /// The layout of an object literal type.
    ObjectLiteral,
    /// The prelude's class of `bigint` values.
    BigInt,
    /// The prelude's class of `symbol` values.
    Symbol,
    RegExp,
    Map,
    Set,
    ArrayBuffer,
    DataView,
    TypedArray(TypedArrayKind),
}

/// The element type of a typed array class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TypedArrayKind {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl TypedArrayKind {
    pub const ALL: [(TypedArrayKind, &'static str); 11] = [
        (Self::Int8, "Int8Array"),
        (Self::Uint8, "Uint8Array"),
        (Self::Uint8Clamped, "Uint8ClampedArray"),
        (Self::Int16, "Int16Array"),
        (Self::Uint16, "Uint16Array"),
        (Self::Int32, "Int32Array"),
        (Self::Uint32, "Uint32Array"),
        (Self::Float32, "Float32Array"),
        (Self::Float64, "Float64Array"),
        (Self::BigInt64, "BigInt64Array"),
        (Self::BigUint64, "BigUint64Array"),
    ];

    /// The size of an element in bytes.
    pub fn size(self) -> u32 {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    /// Whether the elements are `bigint`s.
    pub fn is_bigint(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }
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
    /// When `Some`, this host module is private and may only be imported by
    /// the listed virtual TypeScript module names (typically the TS wrapper
    /// modules bundled in the same extension).
    pub allowed_importers: Option<Vec<String>>,
    /// When `Some`, calling this function is the backend primitive `prim`:
    /// the call compiles to that instruction instead of a host call (design
    /// doc 11.13, stage 2a-3). The host still implements the function, for
    /// uses as a value.
    pub prim: Option<Prim>,
}

/// A backend primitive a host function may be bound to (see
/// [`HostSig::prim`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Prim {
    /// [`ExprKind::Math`]: `number` operands and result.
    Math(MathOp),
    /// [`ExprKind::Intrinsic`].
    Intrinsic(Intrinsic),
    /// A dedicated MIR instruction (see [`InstPrim`]).
    Inst(InstPrim),
    /// Type reflection: a declared generic function `f<T>(): i32` whose
    /// result is the index of the description of `T` in
    /// [`Program::types`] (a constant of each instance).
    TypeOf,
    /// Operator overloading: `operator(op: string): void`, used only as a
    /// method decorator (`@operator("+")`) in the prelude and extension
    /// modules; the checker binds the operator to the decorated method.
    /// Never called.
    Operator,
}

impl From<Intrinsic> for Prim {
    fn from(op: Intrinsic) -> Self {
        Prim::Intrinsic(op)
    }
}

impl From<InstPrim> for Prim {
    fn from(op: InstPrim) -> Self {
        Prim::Inst(op)
    }
}

/// Host functions MIR lowers to dedicated instructions rather than to
/// intrinsics (so no backend sees them as such).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum InstPrim {
    /// `StrCodeUnit(s, i)`: `s.charCodeAt(i)`.
    StrCodeUnit,
    /// Reflection on `unknown` values (the `reflect` module; design doc
    /// 8.4, 11.14), the runtime's type-directed lookups: `ReflectGet(o,
    /// key)` a property or array element (`undefined` if absent),
    /// `ReflectLength(a)` an array's length, `ReflectCall(o, name,
    /// args...)` calls method `name` (a string) of `o`, `ReflectApply(f,
    /// args...)` calls the function `f` with the arguments (any number).
    ReflectGet,
    ReflectLength,
    ReflectCall,
    ReflectApply,
    /// `ReflectProp(o, key)`: the property as JavaScript reads it (an
    /// accessor property calls its getter; design doc 11.17).
    ReflectProp,
    /// `ReflectSet(o, key, value)`: `o[key] = value` on `any` values;
    /// gives `value`.
    ReflectSet,
}

/// What a host entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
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
    /// The methods with a rest parameter: calls through `any` pass the
    /// arguments from its position on as its array.
    pub rest_methods: Vec<FuncId>,
    /// Runs the module's top-level statements.
    pub init: FuncId,
    pub exports: Vec<Export>,
    pub hosts: Vec<HostSig>,
    pub errors: Option<ErrorClasses>,
    /// Static types described for the runtime library (see [`TypeDesc`]).
    pub types: Vec<TypeDesc>,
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
    /// The end of a `switch` with a case for every member of the union of
    /// its subject: unreachable for the types (as in TypeScript); at run
    /// time (a value outside its type) execution continues after it.
    Exhausted,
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
    pub syntax_error: ClassId,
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
    Undefined,
}

/// A runtime type test on a union value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeTest {
    Null,
    Undefined,
    /// `null` or `undefined`.
    Nullish,
    /// A (boxed) value of a primitive type: numbers and booleans.
    Prim(Ty),
    /// A (boxed) number of any representation (`typeof` is "number").
    Number,
    Str,
    Array,
    /// An array whose elements are references (`any[]`, `string[]`, arrays
    /// of objects), not numbers or booleans stored as they are.
    RefArray,
    Function,
    /// `typeof` gives this.
    TypeOf(TypeOfTag),
    /// A closure whose type, where it was made, is this function type: it
    /// can be called as one (another function's arguments and result need
    /// conversions, unless the types agree in ways not looked into).
    FnType(Ty),
    /// An instance of the class or a subclass.
    Class(ClassId),
    /// Any object that is not a string, array or function (`typeof` is
    /// "object").
    Object,
    /// A value of the interface (a class instance, string or array that
    /// has an itable for it).
    Iface(IfaceId),
}

/// What `typeof` gives for values no other [`TypeTest`] tells exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TypeOfTag {
    Object,
    Function,
    BigInt,
    Symbol,
}

impl TypeOfTag {
    /// In the order of their discriminants.
    pub const ALL: [Self; 4] = [Self::Object, Self::Function, Self::BigInt, Self::Symbol];

    pub fn name(self) -> &'static str {
        match self {
            Self::Object => "object",
            Self::Function => "function",
            Self::BigInt => "bigint",
            Self::Symbol => "symbol",
        }
    }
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
    /// Inside the step closure of a generator or async function: mutable
    /// inline capture slot `index` (not shared outside the step closure, so
    /// it needs no heap box).
    CaptureSlot(u32),
    /// Inside a closure: the variable in captured box `index`.
    CaptureBox(u32),
    /// Inside the step function of a generator or async function: the
    /// variable in the box held by captured box `index` (a variable
    /// captured by closures and declared again on each loop iteration,
    /// which makes a new box: see [`ExprKind::CellLet`]).
    CaptureCell(u32),
}

/// What a value that must not be `null` / `undefined` is used for (see
/// [`ExprKind::Deref`]), naming the property as JavaScript's messages do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Reading property (or calling method) `.0`.
    Read(String),
    /// Writing property `.0`.
    Write(String),
    /// Calling the function value written as `.0` (`f`, `o.f`).
    Call(String),
}

/// The operator of a compound assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundOp {
    Arith(BinOp),
    /// `s += x` on a string (the value is already a string).
    Concat,
}

/// `Math` functions on `number` (standard library S1). Some compile to a
/// single instruction, the others call [`eval_math`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MathOp {
    Sqrt,
    Floor,
    Ceil,
    Trunc,
    Abs,
    Round,
    Sign,
    Min,
    Max,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Sinh,
    Cosh,
    Tanh,
    Asinh,
    Acosh,
    Atanh,
    Exp,
    Expm1,
    Log,
    Log2,
    Log10,
    Log1p,
    Pow,
    Cbrt,
    Hypot,
    Fround,
    Random,
}

impl MathOp {
    /// All functions, indexed by `op as usize`.
    pub const ALL: [MathOp; 33] = {
        use MathOp::*;
        [
            Sqrt, Floor, Ceil, Trunc, Abs, Round, Sign, Min, Max, Sin, Cos, Tan, Asin, Acos, Atan,
            Atan2, Sinh, Cosh, Tanh, Asinh, Acosh, Atanh, Exp, Expm1, Log, Log2, Log10, Log1p, Pow,
            Cbrt, Hypot, Fround, Random,
        ]
    };

    /// The function of `Math.name` and its number of operands.
    pub fn by_name(name: &str) -> Option<(MathOp, usize)> {
        use MathOp::*;
        Some(match name {
            "sqrt" => (Sqrt, 1),
            "floor" => (Floor, 1),
            "ceil" => (Ceil, 1),
            "trunc" => (Trunc, 1),
            "abs" => (Abs, 1),
            "round" => (Round, 1),
            "sign" => (Sign, 1),
            "min" => (Min, 2),
            "max" => (Max, 2),
            "sin" => (Sin, 1),
            "cos" => (Cos, 1),
            "tan" => (Tan, 1),
            "asin" => (Asin, 1),
            "acos" => (Acos, 1),
            "atan" => (Atan, 1),
            "atan2" => (Atan2, 2),
            "sinh" => (Sinh, 1),
            "cosh" => (Cosh, 1),
            "tanh" => (Tanh, 1),
            "asinh" => (Asinh, 1),
            "acosh" => (Acosh, 1),
            "atanh" => (Atanh, 1),
            "exp" => (Exp, 1),
            "expm1" => (Expm1, 1),
            "log" => (Log, 1),
            "log2" => (Log2, 1),
            "log10" => (Log10, 1),
            "log1p" => (Log1p, 1),
            "pow" => (Pow, 2),
            "cbrt" => (Cbrt, 1),
            "hypot" => (Hypot, 2),
            "fround" => (Fround, 1),
            "random" => (Random, 0),
            _ => return None,
        })
    }
}

thread_local! {
    static RANDOM_STATE: std::cell::Cell<u64> = std::cell::Cell::new({
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        t | 1
    });
}

/// Evaluates a `Math` function with JavaScript semantics (`b` is ignored
/// by functions of one operand, both by `random`). A NaN result is the
/// plain NaN, never `undefined` / `null` in a `number` slot (NaN payloads
/// that some functions, such as `abs`, would pass through).
pub fn eval_math(op: MathOp, a: f64, b: f64) -> f64 {
    let r = eval_math_raw(op, a, b);
    if r.is_nan() {
        f64::NAN
    } else {
        r
    }
}

fn eval_math_raw(op: MathOp, a: f64, b: f64) -> f64 {
    use MathOp::*;
    match op {
        Sqrt => a.sqrt(),
        Floor => a.floor(),
        Ceil => a.ceil(),
        Trunc => a.trunc(),
        Abs => a.abs(),
        // Halves round up (towards +Infinity); the sign of zero is kept.
        Round => {
            if !a.is_finite() || a == 0.0 {
                return a;
            }
            let r = a.floor();
            let r = if a - r >= 0.5 { r + 1.0 } else { r };
            if r == 0.0 && a < 0.0 {
                -0.0
            } else {
                r
            }
        }
        Sign => {
            if a > 0.0 {
                1.0
            } else if a < 0.0 {
                -1.0
            } else {
                a
            }
        }
        Min => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a == b {
                // -0 is less than +0.
                if a.is_sign_negative() {
                    a
                } else {
                    b
                }
            } else {
                a.min(b)
            }
        }
        Max => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a == b {
                if a.is_sign_negative() {
                    b
                } else {
                    a
                }
            } else {
                a.max(b)
            }
        }
        Sin => a.sin(),
        Cos => a.cos(),
        Tan => a.tan(),
        Asin => a.asin(),
        Acos => a.acos(),
        Atan => a.atan(),
        Atan2 => a.atan2(b),
        Sinh => a.sinh(),
        Cosh => a.cosh(),
        Tanh => a.tanh(),
        Asinh => a.asinh(),
        Acosh => a.acosh(),
        Atanh => a.atanh(),
        Exp => a.exp(),
        Expm1 => a.exp_m1(),
        Log => a.ln(),
        Log2 => a.log2(),
        Log10 => a.log10(),
        Log1p => a.ln_1p(),
        Pow => {
            // JavaScript: 1 ** NaN and (+-1) ** +-Infinity are NaN.
            if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
                f64::NAN
            } else {
                a.powf(b)
            }
        }
        Cbrt => a.cbrt(),
        Hypot => a.hypot(b),
        Fround => a as f32 as f64,
        Random => RANDOM_STATE.with(|s| {
            // xorshift64*
            let mut x = s.get();
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            s.set(x);
            let r = x.wrapping_mul(0x2545_f491_4f6c_dd1d);
            (r >> 11) as f64 / (1u64 << 53) as f64
        }),
    }
}

/// Standard library functions implemented in the runtime (S2), called
/// with raw arguments (see `tsl_runtime::Heap::intrinsic`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Intrinsic {
    StrCharAt,
    StrCodePointAt,
    StrAt,
    StrIndexOf,
    StrLastIndexOf,
    StrIncludes,
    StrStartsWith,
    StrEndsWith,
    StrSlice,
    StrSubstring,
    StrUpper,
    StrLower,
    StrTrim,
    StrTrimStart,
    StrTrimEnd,
    StrPadStart,
    StrPadEnd,
    StrRepeat,
    StrSplit,
    StrReplace,
    StrReplaceAll,
    StrCompare,
    /// `String.fromCharCode(unit)`, `String.fromCodePoint(code point)`.
    StrFromCharCode,
    StrFromCodePoint,
    NumToString,
    NumToFixed,
    ParseInt,
    ParseFloat,
    ConsoleLog,
    ConsoleError,
    /// Hashes of `Map` / `Set` keys (`i32`), consistent with `===`
    /// (SameValueZero): numbers, strings, references by identity, and
    /// union / `any` values by their runtime kind.
    HashNum,
    HashStr,
    HashRef,
    HashValue,
    /// `JSON.stringify(value, indent, allowlist)` (`native:json`).
    JsonStringify,
    /// `parse<T>(text, type)` (`native:json`): `text` parsed straight
    /// into a value of type `Program::types[type]`, checked as it is
    /// parsed; fails with a `SyntaxError` or `TypeError`. The result is a
    /// reference unless the type is a primitive.
    JsonParse,
    AnyKeys,
    /// `"prop" in obj` on union / `any` values (returns boolean 0/1).
    AnyHas,
    /// `AnyDefine(obj, key, value, get, set, flags)` (`native:object`):
    /// defines property `key` in the object's dynamic area (design doc
    /// 11.17), replacing what it had: an accessor property with getter /
    /// setter `get` / `set` (functions or `undefined`) when `flags & 1`,
    /// else a data property of `value`; enumerable when `flags & 2`.
    AnyDefine,
    /// `AnyDelete(obj, key)` (`native:object`): removes property `key`
    /// from the object's dynamic area; whether the object no longer has
    /// it (`false` for a declared field).
    AnyDelete,
    /// `OwnKeys(obj)` (`native:object`): the names of the own enumerable
    /// properties an object spread copies (`{ ...o }`): declared fields,
    /// an object literal's getters and methods, the properties of its
    /// dynamic area, a dictionary's keys; none for other values.
    OwnKeys,
    /// `Date.now()`: milliseconds since the Unix epoch; `performance.now()`:
    /// milliseconds (with a fraction) since the process started (S6).
    DateNow,
    PerfNow,
    /// A `console.log` argument as text (Node's `util.inspect` format;
    /// strings as they are).
    Inspect,
    /// Regular expressions (C6b, `tsl_runtime::regex`):
    /// `RegexCompile(source, flags)` gives a handle (`number`);
    /// `RegexExec(handle, text, start)` the match as start / end pairs
    /// (`number[]`, empty if none); `RegexNames(handle)` the group names
    /// (`string[]`); `RegexReplace(handle, text, replacement, all)` the
    /// replaced text.
    RegexCompile,
    RegexExec,
    RegexExecParts,
    RegexNames,
    RegexReplace,
    /// Pre-allocates backing capacity for an array without changing its length:
    /// `ArrayReserve(array, capacity)`.
    ArrayReserve,
    /// The extra reference of an array (`RegExpMatchArray` details) and
    /// setting it: `ArrayExtra(array)`, `ArraySetExtra(array, value)` (the
    /// result is the array).
    ArrayExtra,
    ArraySetExtra,
    /// Weak reference & ephemeron primitives backing `WeakRef`, `WeakMap`,
    /// `WeakSet`.
    WeakRefNew,
    WeakRefDeref,
    EphemeronNew,
    EphemeronKey,
    EphemeronVal,
    EphemeronSetVal,
    /// `ReflectDeepEqual(a, b, strict)`: deep equality by reflection over
    /// the runtime layout (`util.isDeepStrictEqual`).
    ReflectDeepEqual,
    /// Byte memory (`native:bytes`, backing `ArrayBuffer` and its views):
    /// `BytesGetX(bytes, offset, littleEndian)` reads the value of type `X`
    /// stored at byte `offset` of the `u8[]` `bytes` (`I8` .. `I32` as
    /// `i32`, `U32`, `F32` and `F64` as `number`, `I64` as `i64`);
    /// `BytesSetN(bytes, offset, value, littleEndian)` stores the low `N`
    /// bits of an `i32` (`8` .. `32`), a `number` (`F32`, `F64`) or an `i64`.
    /// A range outside `bytes` is a `RangeError`. `BytesElemIndex(index,
    /// length)` is `index` as an `i32` when it is an integer in
    /// `0..length`, otherwise a `RangeError` (element reads of typed arrays);
    /// `BytesElemSlot(index, length)` the same but -1 instead of the error
    /// (element writes, ignored out of range).
    BytesGetI8,
    BytesGetU8,
    BytesGetI16,
    BytesGetU16,
    BytesGetI32,
    BytesGetU32,
    BytesGetF32,
    BytesGetF64,
    BytesGetI64,
    BytesSet8,
    BytesSet16,
    BytesSet32,
    BytesSetF32,
    BytesSetF64,
    BytesSetI64,
    BytesElemIndex,
    BytesElemSlot,
    /// `SetLength(target, length)`: assigns the `length` of an array or a
    /// string (`Heap::set_length`: shortens an array; a `RangeError` for a
    /// greater or invalid length, a `TypeError` for a string).
    SetLength,
}

impl Intrinsic {
    /// Whether the result is a reference (a string or an array; `null`
    /// for `at` out of range), which the caller must keep as a GC root.
    /// `JsonParse` depends on its type argument (see `TypeDesc::is_ref`).
    pub fn returns_ref(self) -> bool {
        use Intrinsic::*;
        matches!(
            self,
            StrCharAt
                | StrAt
                | StrSlice
                | StrSubstring
                | StrUpper
                | StrLower
                | StrTrim
                | StrTrimStart
                | StrTrimEnd
                | StrPadStart
                | StrPadEnd
                | StrRepeat
                | StrSplit
                | StrReplace
                | StrReplaceAll
                | StrFromCharCode
                | StrFromCodePoint
                | NumToString
                | NumToFixed
                | JsonStringify
                | AnyKeys
                | OwnKeys
                | Inspect
                | RegexExec
                | RegexExecParts
                | RegexNames
                | RegexReplace
                | ArrayExtra
                | WeakRefNew
                | WeakRefDeref
                | EphemeronNew
                | EphemeronKey
                | EphemeronVal
        )
    }

    /// All functions, indexed by `op as usize`.
    pub const ALL: [Intrinsic; 77] = {
        use Intrinsic::*;
        [
            StrCharAt,
            StrCodePointAt,
            StrAt,
            StrIndexOf,
            StrLastIndexOf,
            StrIncludes,
            StrStartsWith,
            StrEndsWith,
            StrSlice,
            StrSubstring,
            StrUpper,
            StrLower,
            StrTrim,
            StrTrimStart,
            StrTrimEnd,
            StrPadStart,
            StrPadEnd,
            StrRepeat,
            StrSplit,
            StrReplace,
            StrReplaceAll,
            StrCompare,
            StrFromCharCode,
            StrFromCodePoint,
            NumToString,
            NumToFixed,
            ParseInt,
            ParseFloat,
            ConsoleLog,
            ConsoleError,
            HashNum,
            HashStr,
            HashRef,
            HashValue,
            JsonStringify,
            JsonParse,
            AnyKeys,
            AnyHas,
            AnyDefine,
            AnyDelete,
            OwnKeys,
            DateNow,
            PerfNow,
            Inspect,
            RegexCompile,
            RegexExec,
            RegexExecParts,
            RegexNames,
            RegexReplace,
            ArrayReserve,
            ArrayExtra,
            ArraySetExtra,
            WeakRefNew,
            WeakRefDeref,
            EphemeronNew,
            EphemeronKey,
            EphemeronVal,
            EphemeronSetVal,
            ReflectDeepEqual,
            BytesGetI8,
            BytesGetU8,
            BytesGetI16,
            BytesGetU16,
            BytesGetI32,
            BytesGetU32,
            BytesGetF32,
            BytesGetF64,
            BytesGetI64,
            BytesSet8,
            BytesSet16,
            BytesSet32,
            BytesSetF32,
            BytesSetF64,
            BytesSetI64,
            BytesElemIndex,
            BytesElemSlot,
            SetLength,
        ]
    };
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
    /// Length of a `string` in UTF-16 code units (an `i32`).
    StrLen(Box<Expr>),
    /// The code point starting at unit `index` of a `string`, as a
    /// `string` (used by `for...of` over strings).
    StrCodePointStr {
        string: Box<Expr>,
        index: Box<Expr>,
    },
    /// The length in units (1 or 2) of the code point starting at `index`.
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
    /// Removes and returns the last element; an empty array is a
    /// `TypeError` (the checker guards it for `pop()`, which is
    /// `T | undefined`; `pop()!` uses it directly).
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
    /// The box of [`Place::CaptureCell`] `index` (to capture it).
    CaptureCellOf(u32),
    /// Declares the variable of [`Place::CaptureCell`] `index` again: a
    /// new box holding `value` (type `void`).
    CellLet {
        index: u32,
        value: Box<Expr>,
    },
    /// A new box holding the box of boxed local `local` (to capture it as
    /// a [`Place::CaptureCell`]).
    NewCell(LocalId),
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
    /// A `Math` function of `number` operands (zero, one or two).
    Math {
        op: MathOp,
        args: Vec<Expr>,
    },
    /// A standard library function of the runtime; may allocate and fail.
    Intrinsic {
        op: Intrinsic,
        args: Vec<Expr>,
    },
    /// A primitive MIR lowers to its own instruction (operations on `any`
    /// values: `InstPrim::ReflectProp` etc.); may call and fail.
    InstPrim {
        op: InstPrim,
        args: Vec<Expr>,
    },
    /// Converts an `any` value to the expression's type, checking at run
    /// time (numbers convert between numeric types); fails with a
    /// `TypeError`.
    CheckedCast(Box<Expr>),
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
    /// `expr!`: fails with a `TypeError` when the value is `null` or
    /// `undefined`.
    NonNull(Box<Expr>),
    /// The value of `expr`, about to be used as `access` says: fails with
    /// JavaScript's `TypeError` when it is `null` or `undefined`
    /// ("Cannot read properties of undefined (reading 'x')").
    Deref {
        expr: Box<Expr>,
        access: Access,
    },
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
    /// `s[index]`: the code unit at `index` of a `string`, as a string.
    /// `index` is an `i32` or a `number`; a non-integer or out-of-range
    /// index is a `RangeError`.
    StrIndex {
        string: Box<Expr>,
        index: Box<Expr>,
    },
    /// `await operand` in an async function (removed by the checker's
    /// state machine rewrite; never reaches MIR): `temp = operand`, then
    /// `subscribe` (`temp.onSettled(#self)`) and suspend; on resumption
    /// the value is `result` (`temp.unwrap()`).
    Await {
        temp: LocalId,
        operand: Box<Expr>,
        subscribe: Box<Expr>,
        result: Box<Expr>,
    },
    /// `yield value` in a generator or async generator (removed like
    /// `Await`): `temp = value`, then `store` (`#g.value = temp` or
    /// `#g.__yield(temp)`) and suspend; on resumption, the value of the
    /// `yield` expression is `resume` (the value passed to `next(v)`).
    Yield {
        temp: Option<LocalId>,
        value: Option<Box<Expr>>,
        store: Option<Box<Expr>>,
        resume: Box<Expr>,
    },
}

/// FNV-1a 64-bit hash of `s`, at compile time (fingerprints of the
/// serialized program formats, see [`SCHEMA_HASH`]).
pub const fn fnv1a(s: &str, mut h: u64) -> u64 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    h
}

/// [`fnv1a`] of all `files`, in order.
pub const fn hash_files(files: &[&str], mut h: u64) -> u64 {
    let mut i = 0;
    while i < files.len() {
        h = fnv1a(files[i], h);
        i += 1;
    }
    h
}

/// Fingerprint of this crate's definitions that compiled programs store
/// (`Intrinsic` and friends): changes whenever their files do.
pub const SCHEMA_HASH: u64 = hash_files(
    &[include_str!("lib.rs"), include_str!("ty.rs")],
    0xcbf2_9ce4_8422_2325,
);
