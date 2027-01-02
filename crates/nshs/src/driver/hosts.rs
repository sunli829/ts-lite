//! The host functions: those every VM has, and the signatures of others read
//! from declarations.

use std::sync::Arc;

use crate::{
    diagnostics::{Diagnostics, FileId, SourceMap},
    hir::{HostKind, HostSig, InstPrim, Intrinsic as I, MathOp, Prim, Ty},
};

/// Reads host function signatures from a declaration file.
pub fn host_declarations(sources: &SourceMap, file: FileId) -> (Vec<HostSig>, Diagnostics) {
    let (decls, mut diags) = crate::syntax::parse_declarations(file, &sources.file(file).text);
    if diags.has_errors() {
        return (Vec::new(), diags);
    }
    let (sigs, more) = crate::types::host_sigs(&decls);
    diags.extend(more);
    (sigs, diags)
}

// The types below, for the tables to be short.
const BOOL: Ty = Ty::Bool;
const F64: Ty = Ty::F64;
const I32: Ty = Ty::I32;
const I64: Ty = Ty::I64;
const NULL: Ty = Ty::Null;
const STR: Ty = Ty::Str;
const UNDEFINED: Ty = Ty::Undefined;
const UNKNOWN: Ty = Ty::Unknown;
const VOID: Ty = Ty::Void;

/// The signatures of functions of `native:` modules, each compiled to a
/// primitive: `module { name(parameters) -> result = primitive; }`. They are
/// private to the prelude.
macro_rules! prims {
    ($($module:literal {
        $($name:literal ($($param:expr),*) -> $ret:expr, $prim:expr;)*
    })*) => {
        [$($(prim($module, $name, vec![$($param),*], $ret, $prim.into())),*),*]
    };
}

thread_local! {
    /// Who may import what only the prelude does.
    static PRELUDE: Arc<[String]> = Arc::new([crate::types::PRELUDE_IMPORTER.into()]);
}

fn prim(module: &str, name: &str, params: Vec<Ty>, ret: Ty, prim: Prim) -> HostSig {
    HostSig {
        module: Some(module.into()),
        kind: HostKind::Function,
        name: name.into(),
        params,
        ret,
        allowed_importers: Some(PRELUDE.with(Arc::clone)),
        prim: Some(prim),
    }
}

/// Host functions every VM provides, registered first (compiled programs
/// refer to host functions by their position): the timers of `setTimeout` /
/// `setInterval` (`prelude/timers.ts`):
///
/// - `__timerStart(ms, id, f)`: calls `f(undefined)` after `ms` milliseconds
///   (from the host's event loop);
/// - `__timerCancel(id)`: cancels the timers started with `id`.
pub fn builtin_hosts() -> Vec<HostSig> {
    let timer = |name: &str, params: Vec<Ty>| HostSig {
        module: None,
        kind: HostKind::Function,
        name: name.into(),
        params,
        ret: Ty::Void,
        allowed_importers: None,
        prim: None,
    };
    let callback = Ty::func(vec![Ty::Undefined], Ty::Void);
    vec![
        timer("__timerStart", vec![Ty::F64, Ty::F64, callback]),
        timer("__timerCancel", vec![Ty::F64]),
    ]
}

/// The functions that are compiled to a primitive ([`HostSig::prim`])
/// wherever they are called, which the compiler adds to the host functions: a
/// program that runs has none of them.
pub(crate) fn primitives() -> Vec<HostSig> {
    let mut hosts = Vec::new();
    hosts.extend(MathOp::ALL.iter().map(|&op| {
        let (name, arity) = math_host(op);
        prim(
            "native:math",
            name,
            vec![Ty::F64; arity],
            Ty::F64,
            Prim::Math(op),
        )
    }));
    hosts.extend(prelude_prims());
    hosts.extend(reflect());
    hosts
}

/// The primitives of the prelude's own modules (`prelude/number.ts`, ...).
fn prelude_prims() -> Vec<HostSig> {
    prims! {
        "native:number" {
            "parseInt"(STR, F64) -> F64, I::ParseInt;
            "parseFloat"(STR) -> F64, I::ParseFloat;
            "now"() -> F64, I::PerfNow;
            "date"() -> F64, I::DateNow;
            "toString"(F64, F64) -> STR, I::NumToString;
            "toFixed"(F64, F64) -> STR, I::NumToFixed;
            "toExponential"(F64, F64) -> STR, I::NumToExponential;
        }
        // The methods of strings: the receiver first.
        "native:string" {
            "charAt"(STR, F64) -> STR, I::StrCharAt;
            "codePointAt"(STR, F64) -> F64, I::StrCodePointAt;
            "at"(STR, F64) -> Ty::union([STR, UNDEFINED]), I::StrAt;
            "indexOf"(STR, STR, F64) -> F64, I::StrIndexOf;
            "lastIndexOf"(STR, STR, F64) -> F64, I::StrLastIndexOf;
            "includes"(STR, STR, F64) -> BOOL, I::StrIncludes;
            "startsWith"(STR, STR, F64) -> BOOL, I::StrStartsWith;
            "endsWith"(STR, STR, F64) -> BOOL, I::StrEndsWith;
            "slice"(STR, F64, F64) -> STR, I::StrSlice;
            "substring"(STR, F64, F64) -> STR, I::StrSubstring;
            "toUpperCase"(STR) -> STR, I::StrUpper;
            "toLowerCase"(STR) -> STR, I::StrLower;
            "trim"(STR) -> STR, I::StrTrim;
            "trimStart"(STR) -> STR, I::StrTrimStart;
            "trimEnd"(STR) -> STR, I::StrTrimEnd;
            "padStart"(STR, F64, STR) -> STR, I::StrPadStart;
            "padEnd"(STR, F64, STR) -> STR, I::StrPadEnd;
            "repeat"(STR, F64) -> STR, I::StrRepeat;
            "encodeUri"(STR, BOOL) -> Ty::union([STR, UNDEFINED]), I::UriEncode;
            "decodeUri"(STR, BOOL) -> Ty::union([STR, UNDEFINED]), I::UriDecode;
            "normalize"(STR, STR) -> STR, I::StrNormalize;
            "charCodeAt"(STR, F64) -> F64, InstPrim::StrCodeUnit;
            "compare"(STR, STR) -> F64, I::StrCompare;
            "fromCharCode"(F64) -> STR, I::StrFromCharCode;
            "fromCodePoint"(F64) -> STR, I::StrFromCodePoint;
        }
        "native:console" {
            "log"(STR) -> VOID, I::ConsoleLog;
            "error"(STR) -> VOID, I::ConsoleError;
            "inspect"(UNKNOWN) -> STR, I::Inspect;
        }
        "native:json" {
            "stringify"(UNKNOWN, UNKNOWN, UNKNOWN) -> UNKNOWN, I::JsonStringify;
            "parse"(STR, I32) -> UNKNOWN, I::JsonParse;
        }
        // Type reflection: `typeOf<T>()` is the index of the description
        // of `T` in the program's type table.
        "native:reflect" {
            "typeOf"() -> I32, Prim::TypeOf;
        }
        // Operator overloading: `@operator("+")` on a method binds the
        // operator to it (never called).
        "native:operator" {
            "operator"(STR) -> VOID, Prim::Operator;
        }
        "native:date" {
            "now"() -> F64, I::DateNow;
            "localOffset"(F64) -> F64, I::DateLocalOffset;
            "iso"(STR) -> F64, I::DateIso;
            "part"(F64, I32, BOOL) -> F64, I::DatePart;
            "isoText"(F64) -> STR, I::DateIsoText;
        }
        // (The fields of the operands, and where the bytes of a big result
        // go.)
        "native:bigint" {
            "binary"(I32, I64, UNKNOWN, I64, UNKNOWN, UNKNOWN) -> I64, I::BigBinary;
            "compare"(I64, UNKNOWN, I64, UNKNOWN) -> I32, I::BigCompare;
            "text"(I64, UNKNOWN, I32) -> STR, I::BigText;
            "toNumber"(I64, UNKNOWN) -> F64, I::BigNumber;
            "fromNumber"(F64, UNKNOWN) -> I64, I::BigFrom;
            "parse"(STR, I32, STR, UNKNOWN) -> I64, I::BigParse;
        }
        // `call(op, spec, value)`: see `crate::runtime::Intl`.
        "native:intl" {
            "call"(STR, STR, STR) -> STR, I::Intl;
        }
        "native:regexp" {
            "compile"(STR, STR) -> F64, I::RegexCompile;
            "exec"(F64, STR, F64) -> Ty::array(F64), I::RegexExec;
            "execParts"(F64, STR, F64, BOOL, Ty::array(I32))
                -> Ty::union([Ty::array(Ty::union([STR, UNDEFINED])), NULL]), I::RegexExecParts;
            "names"(F64) -> Ty::array(STR), I::RegexNames;
            "replace"(F64, STR, STR, F64) -> STR, I::RegexReplace;
        }
        "native:hash" {
            "str"(STR) -> I32, I::HashStr;
            "num"(F64) -> I32, I::HashNum;
            "value"(UNKNOWN) -> I32, I::HashValue;
            "ref"(UNKNOWN) -> I32, I::HashRef;
            "find"(UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN) -> I32, I::HashFind;
            "findNum"(UNKNOWN, UNKNOWN, UNKNOWN, F64) -> I32, I::HashFindNum;
            "findWeak"(UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN) -> I32, I::HashFindWeak;
            "addAll"(UNKNOWN, UNKNOWN, UNKNOWN, UNKNOWN, I32) -> I32, I::HashAdd;
            "fill"(UNKNOWN, UNKNOWN, I32) -> VOID, I::HashFill;
        }
        // Typed by the prelude's `declare module` (generic).
        "native:weak" {
            "newRef"(UNKNOWN) -> UNKNOWN, I::WeakRefNew;
            "deref"(UNKNOWN) -> UNKNOWN, I::WeakRefDeref;
            "newEntry"(UNKNOWN, UNKNOWN) -> UNKNOWN, I::EphemeronNew;
            "entryKey"(UNKNOWN) -> UNKNOWN, I::EphemeronKey;
            "entryValue"(UNKNOWN) -> UNKNOWN, I::EphemeronVal;
            "setEntryValue"(UNKNOWN, UNKNOWN) -> VOID, I::EphemeronSetVal;
        }
        "native:array" {
            "reserve"(UNKNOWN, F64) -> VOID, I::ArrayReserve;
            "vacate"(UNKNOWN, F64) -> VOID, I::ArrayVacate;
            "move"(UNKNOWN, I32, I32, I32) -> BOOL, I::ArrayMove;
            "append"(UNKNOWN, UNKNOWN, I32, I32) -> BOOL, I::ArrayAppend;
            "appendAny"(UNKNOWN, UNKNOWN) -> BOOL, I::ArrayAppendAny;
            "lengthAny"(UNKNOWN) -> I32, I::ArrayLenAny;
            "atAny"(UNKNOWN, I32) -> UNKNOWN, I::ArrayAtAny;
            "sortText"(UNKNOWN) -> BOOL, I::ArraySortText;
            "find"(UNKNOWN, UNKNOWN, F64) -> I32, I::ArrayFind;
            "findNumber"(UNKNOWN, F64, F64, BOOL) -> I32, I::ArrayFindNumber;
            "findBoolean"(UNKNOWN, BOOL, F64) -> I32, I::ArrayFindBoolean;
            "interpreted"() -> BOOL, I::Interpreted;
            "joined"(UNKNOWN, STR) -> UNKNOWN, I::ArrayJoined;
            "templateStrings"(UNKNOWN, UNKNOWN) -> UNKNOWN, I::ArraySetExtra;
        }
        "native:regexp" {
            "execArray"(UNKNOWN, UNKNOWN) -> UNKNOWN, I::ArraySetExtra;
            "matchArray"(UNKNOWN, UNKNOWN) -> UNKNOWN, I::ArraySetExtra;
            "indicesArray"(UNKNOWN, UNKNOWN) -> UNKNOWN, I::ArraySetExtra;
        }
        // Properties of objects' dynamic areas (design doc 11.17), for
        // `Object.defineProperty` and friends.
        "native:object" {
            "define"(UNKNOWN, STR, UNKNOWN, UNKNOWN, UNKNOWN, I32) -> BOOL, I::AnyDefine;
            "accessor"(UNKNOWN, STR) -> UNKNOWN, I::AnyAccessor;
            "attributes"(UNKNOWN, STR) -> I32, I::AnyAttributes;
            "deleteProperty"(UNKNOWN, STR) -> BOOL, I::AnyDelete;
            "hasOwn"(UNKNOWN, STR) -> BOOL, I::AnyHasOwn;
            "ownAre"(UNKNOWN, STR) -> BOOL, I::AnyOwnAre;
            "boundTo"(UNKNOWN) -> UNKNOWN, I::FnBound;
            "arrange"(UNKNOWN, Ty::array(STR)) -> VOID, I::AnyArrange;
            "spread"(UNKNOWN, UNKNOWN) -> I32, I::AnySpread;
            "arrangeAs"(UNKNOWN, UNKNOWN, Ty::array(STR)) -> BOOL, I::AnyArrangeAs;
            "symbolNames"(UNKNOWN) -> Ty::array(STR), I::AnySymbols;
            "ownNames"(UNKNOWN, BOOL) -> Ty::array(STR), I::AnyNames;
            "classNames"(UNKNOWN) -> Ty::array(STR), I::ClassNames;
            "classMethods"(STR) -> Ty::array(STR), I::ClassMethods;
            "blank"(STR, UNKNOWN) -> UNKNOWN, I::AnyBlank;
        }
        // Typed loads and stores in a `u8[]` (`prelude/arraybuffer.ts`): the
        // bytes, the index, (the value,) and whether they are little-endian.
        "native:bytes" {
            "getInt8"(UNKNOWN, I32, BOOL) -> I32, I::BytesGetI8;
            "getUint8"(UNKNOWN, I32, BOOL) -> I32, I::BytesGetU8;
            "getInt16"(UNKNOWN, I32, BOOL) -> I32, I::BytesGetI16;
            "getUint16"(UNKNOWN, I32, BOOL) -> I32, I::BytesGetU16;
            "getInt32"(UNKNOWN, I32, BOOL) -> I32, I::BytesGetI32;
            "getUint32"(UNKNOWN, I32, BOOL) -> F64, I::BytesGetU32;
            "getFloat32"(UNKNOWN, I32, BOOL) -> F64, I::BytesGetF32;
            "getFloat64"(UNKNOWN, I32, BOOL) -> F64, I::BytesGetF64;
            "getInt64"(UNKNOWN, I32, BOOL) -> I64, I::BytesGetI64;
            "set8"(UNKNOWN, I32, I32, BOOL) -> VOID, I::BytesSet8;
            "set16"(UNKNOWN, I32, I32, BOOL) -> VOID, I::BytesSet16;
            "set32"(UNKNOWN, I32, I32, BOOL) -> VOID, I::BytesSet32;
            "setFloat32"(UNKNOWN, I32, F64, BOOL) -> VOID, I::BytesSetF32;
            "setFloat64"(UNKNOWN, I32, F64, BOOL) -> VOID, I::BytesSetF64;
            "setInt64"(UNKNOWN, I32, I64, BOOL) -> VOID, I::BytesSetI64;
            "elemIndex"(F64, I32) -> I32, I::BytesElemIndex;
            "elemSlot"(F64, I32) -> I32, I::BytesElemSlot;
            "copy"(UNKNOWN, I32, UNKNOWN, I32, I32) -> VOID, I::BytesCopy;
            "repeat"(UNKNOWN, I32, I32, I32) -> VOID, I::BytesRepeat;
            "grow"(UNKNOWN, I32) -> VOID, I::BytesGrow;
        }
    }
    .into()
}

/// `reflect`: reflection on `unknown` values, for any module (design doc 8.4,
/// 11.14).
fn reflect() -> impl Iterator<Item = HostSig> {
    let values = prims! {
        "reflect" {
            "getField"(UNKNOWN, UNKNOWN) -> UNKNOWN, InstPrim::ReflectGet;
            "lengthOf"(UNKNOWN) -> UNKNOWN, InstPrim::ReflectLength;
            "fieldNames"(UNKNOWN) -> Ty::array(STR), I::AnyKeys;
            "hasField"(UNKNOWN, STR) -> BOOL, I::AnyHas;
            "deepEqual"(UNKNOWN, UNKNOWN, BOOL) -> BOOL, I::ReflectDeepEqual;
            "inspect"(UNKNOWN) -> STR, I::Inspect;
        }
    };
    // `callMethod0` ... `callMethod4`: calls a method, named by a string,
    // of a value.
    let methods = (0..=4).map(|n| {
        let mut params = vec![UNKNOWN, STR];
        params.extend(std::iter::repeat_n(UNKNOWN, n));
        let name = format!("callMethod{n}");
        prim(
            "reflect",
            &name,
            params,
            UNKNOWN,
            InstPrim::ReflectCall.into(),
        )
    });
    // `call0` ... `call6`: calls a function.
    let functions = (0..=6).map(|n| {
        let params = vec![UNKNOWN; n + 1];
        let name = format!("call{n}");
        prim(
            "reflect",
            &name,
            params,
            UNKNOWN,
            InstPrim::ReflectApply.into(),
        )
    });
    (values.into_iter().chain(methods).chain(functions)).map(|h| HostSig {
        allowed_importers: None,
        ..h
    })
}

/// The `native:math` name and operand count of `op` (`min`, `max` and
/// `hypot` take two operands there).
pub fn math_host(op: crate::hir::MathOp) -> (&'static str, usize) {
    use crate::hir::MathOp::*;
    match op {
        Sqrt => ("sqrt", 1),
        Floor => ("floor", 1),
        Ceil => ("ceil", 1),
        Trunc => ("trunc", 1),
        Abs => ("abs", 1),
        Round => ("round", 1),
        Sign => ("sign", 1),
        Min => ("min", 2),
        Max => ("max", 2),
        Sin => ("sin", 1),
        Cos => ("cos", 1),
        Tan => ("tan", 1),
        Asin => ("asin", 1),
        Acos => ("acos", 1),
        Atan => ("atan", 1),
        Atan2 => ("atan2", 2),
        Sinh => ("sinh", 1),
        Cosh => ("cosh", 1),
        Tanh => ("tanh", 1),
        Asinh => ("asinh", 1),
        Acosh => ("acosh", 1),
        Atanh => ("atanh", 1),
        Exp => ("exp", 1),
        Expm1 => ("expm1", 1),
        Log => ("log", 1),
        Log2 => ("log2", 1),
        Log10 => ("log10", 1),
        Log1p => ("log1p", 1),
        Pow => ("pow", 2),
        Cbrt => ("cbrt", 1),
        Hypot => ("hypot", 2),
        Fround => ("fround", 1),
        Random => ("random", 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A result that is an object is kept alive by who gets it: native code
    /// asks `Intrinsic::returns_ref`, which must agree with the declarations.
    #[test]
    fn results_that_are_objects_are_known() {
        let mut wrong = Vec::new();
        for sig in prelude_prims() {
            let Some(Prim::Intrinsic(op)) = sig.prim else {
                continue;
            };
            // (Of the type it is given.)
            if op != I::JsonParse && op.returns_ref() != sig.ret.is_reference() {
                wrong.push((sig.name, op));
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
