//! Types.
//!
//! A [`Ty`] is a small copyable handle into a process-wide interner, so
//! composite types (arrays, and later classes, functions, ...) can be
//! compared with `==` and passed around freely. Primitive types have fixed
//! handles and are used like enum variants: `Ty::F64`, `Ty::Str`, ...

use std::{
    fmt::{self, Write},
    sync::{
        atomic::{AtomicPtr, Ordering},
        OnceLock, RwLock,
    },
};

use crate::diagnostics::map::HashMap;

/// The name of `T` among the properties of a [`TyKind::Ext`] that is
/// `[A, ...T[]]` (see [`Ty::rest_elem`]).
pub const REST: &str = "...";

/// An nshs type.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ty(u32);

/// What the fields of an object type are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ObjectKind {
    /// The properties of an object type.
    Object,
    /// The elements of a tuple.
    Tuple,
    /// Those of a tuple stored as an array although their representations
    /// differ.
    ArrayTuple,
    /// Those of a tuple whose elements from this one on may be missing
    /// (`[A, B?]`): always stored as an array, of the ones there are.
    OptionalTuple(u32),
    /// The properties of an object type of which those with their bits set
    /// are optional, `x?: T` (bit 31: all from there on). Only in what
    /// `Object.values` takes (see `types::optional`): for anything else
    /// optional ones are of a type with `undefined`, as any property may be.
    Optional(u32),
}

impl ObjectKind {
    pub fn is_tuple(self) -> bool {
        !matches!(self, ObjectKind::Object | ObjectKind::Optional(_))
    }

    /// Whether the property at `i` is optional (see [`Self::Optional`]).
    pub fn is_optional(self, i: usize) -> bool {
        matches!(self, ObjectKind::Optional(bits) if bits >> i.min(31) & 1 == 1)
    }

    /// A number for it, another for each kind.
    pub fn code(self) -> u64 {
        match self {
            ObjectKind::Object => 0,
            ObjectKind::Tuple => 1,
            ObjectKind::ArrayTuple => 2,
            ObjectKind::OptionalTuple(n) => 3 + u64::from(n),
            ObjectKind::Optional(bits) => (1 << 40) + u64::from(bits),
        }
    }

    /// Whether it is of tuples stored as arrays whatever their elements are.
    pub fn is_array_tuple(self) -> bool {
        matches!(self, ObjectKind::ArrayTuple | ObjectKind::OptionalTuple(_))
    }
}

/// The structure of a type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TyKind {
    /// `number` / `f64`.
    F64,
    F32,
    I32,
    I64,
    U8,
    Bool,
    Str,
    Void,
    /// The type of expressions that never complete. Assignable to every
    /// type.
    Never,
    /// Produced after a type error so that checking can continue without
    /// cascading errors. Assignable to and from every type.
    Error,
    /// `T[]`
    Array(Ty),
    /// `readonly T[]`: an array that is only read (the same values as
    /// `T[]`, which is assignable to it); covariant in references.
    ReadonlyArray(Ty),
    /// The result of a regular expression match (C6b): an array of
    /// `string | undefined` (groups that did not participate are
    /// `undefined`) with `index`, `input` and `groups` kept in the array's
    /// extra reference. `RegExpExecArray` (`true`, from `exec`, always has
    /// `index` and `input`) or `RegExpMatchArray` (`false`). A subtype of
    /// `(string | undefined)[]`, and the first of the second.
    MatchArray(bool),
    /// Some of the groups of such a result (`m.slice(1)`), without its
    /// `index`. TypeScript takes all for strings.
    MatchGroups,
    /// `RegExpIndicesArray` (ES2022 `d` flag): array of `[number, number] |
    /// undefined` with optional `.groups` kept in the array's extra reference.
    MatchIndices(Ty),
    /// `TemplateStringsArray`: the strings of a tagged template, with their
    /// `raw` ones kept in the array's extra reference.
    TemplateStrings,
    /// An instance of a class, identified by a process-wide unique id
    /// (see [`Ty::new_class`]).
    Class(ClassUid),
    /// A declared interface (see [`Ty::new_interface`]); compatibility
    /// with it is structural.
    Interface(ClassUid),
    /// An object type literal: properties sorted by name. Structural.
    /// Or a tuple's: its elements by index.
    Object(Vec<(String, Ty)>, ObjectKind),
    /// A function type: parameters, return type, and whether the last
    /// parameter is a rest parameter (an array of the remaining
    /// arguments).
    Func(Vec<Ty>, Ty, bool),
    /// The type of `null`.
    Null,
    /// The type of `undefined`.
    Undefined,
    /// `Record<string, T>` / `{ [k: string]: T }`: a hash table with
    /// string keys (design doc 1.2.2).
    Dict(Ty),
    /// `unknown`: any value; must be narrowed or cast before use.
    Unknown,
    /// `any`: any value, used as it is: its members, calls and operators
    /// are resolved at run time, and it converts to other types with a
    /// check (design doc 11.17). Represented as `unknown`.
    Any,
    /// `C & { p?: T, ... }`: an instance of class `C` (the first, which
    /// it is used as) with properties the class does not declare, read
    /// and written by name in the object (its dynamic area, design doc
    /// 11.17) and checked against their types. Properties sorted by name.
    ///
    /// Or `T[] & { p?: U, ... }`, an array with such properties. Those named
    /// by an index are the elements it always has: `[A, ...T[]]` is the array
    /// of the common type with the property `0: A`, its elements read from
    /// the array and checked likewise, and `T` under the name [`REST`] where
    /// it is less than the common type.
    Ext(Ty, Vec<(String, Ty)>),
    /// `object`: any non-primitive value (not `null` / `undefined`); the
    /// representation of `unknown`, and like it must be narrowed before
    /// use.
    AnyObject,
    /// `Function`: any function or class. The representation of `unknown`;
    /// it is used as `any` is.
    AnyFunction,
    /// Literal types of one base (`string`, `number` or `boolean`): `"a"`,
    /// `"a" | "b"`, `1 | 2`, `true`. The values are sorted and distinct;
    /// values are represented as the base (a set of string literals is a
    /// string, not a union). `true | false` is `boolean`.
    Literal(Ty, Vec<Lit>),
    /// A union of two or more distinct non-union types, sorted by handle.
    /// Its values are references: `undefined` is 0 and `null` a small
    /// constant, reference members are stored as they are and value
    /// members (numbers, booleans) are boxed.
    Union(Vec<Ty>),
}

/// The value of a literal type.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Lit {
    Bool(bool),
    /// The bits of the number (`-0` is `0`).
    Num(u64),
    Str(String),
}

impl Lit {
    /// The literal of the number `x`.
    pub fn num(x: f64) -> Lit {
        Lit::Num(if x == 0.0 {
            0f64.to_bits()
        } else {
            x.to_bits()
        })
    }

    /// The base type of literals of this kind.
    pub fn base(&self) -> Ty {
        match self {
            Lit::Bool(_) => Ty::Bool,
            Lit::Num(_) => Ty::F64,
            Lit::Str(_) => Ty::Str,
        }
    }
}

impl fmt::Display for Lit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Lit::Bool(b) => write!(f, "{b}"),
            Lit::Num(bits) => write!(f, "{}", f64::from_bits(*bits)),
            Lit::Str(s) => write!(f, "{s:?}"),
        }
    }
}

/// Process-wide unique identity of a class declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClassUid(pub u32);

static PRIMITIVES: [TyKind; 16] = [
    TyKind::F64,
    TyKind::F32,
    TyKind::I32,
    TyKind::I64,
    TyKind::U8,
    TyKind::Bool,
    TyKind::Str,
    TyKind::Void,
    TyKind::Never,
    TyKind::Error,
    TyKind::Null,
    TyKind::Unknown,
    TyKind::Undefined,
    TyKind::AnyObject,
    TyKind::Any,
    TyKind::AnyFunction,
];

/// The structures of the types by handle, read without a lock (the checker
/// asks for one at every step). They are never freed, nor is their place. The
/// first ones, which are all that most programs have, are in a table of a
/// fixed size (whose pages take no memory until they are used), and of the
/// blocks after it each holds as many as all before it together.
struct Kinds {
    first: [AtomicPtr<TyKind>; Self::FIRST as usize],
    blocks: [OnceLock<Box<[AtomicPtr<TyKind>]>>; Self::BLOCKS],
}

static KINDS: Kinds = Kinds {
    first: [const { AtomicPtr::new(std::ptr::null_mut()) }; Kinds::FIRST as usize],
    blocks: [const { OnceLock::new() }; Kinds::BLOCKS],
};

impl Kinds {
    /// The size of the first table.
    const FIRST: u32 = 1 << 17;
    /// Enough for every handle.
    const BLOCKS: usize = 32 - Self::FIRST.ilog2() as usize;

    /// The block of type `i`, which is not in the first table, and the first
    /// type in it (and so its size).
    fn block(i: u32) -> (usize, u32) {
        let block = (i / Self::FIRST).ilog2();
        (block as usize, Self::FIRST << block)
    }

    /// [`Self::get`] in the first table, where nearly all are.
    #[inline(always)]
    fn in_first(&self, i: u32) -> Option<&'static TyKind> {
        let kind = self.first.get(i as usize)?;
        // SAFETY: as in `get`.
        unsafe { kind.load(Ordering::Acquire).as_ref() }
    }

    fn get(&self, i: u32) -> Option<&'static TyKind> {
        let kind = match self.first.get(i as usize) {
            Some(kind) => kind,
            None => {
                let (block, start) = Self::block(i);
                &self.blocks[block].get()?[(i - start) as usize]
            }
        };
        // SAFETY: null, or of a `&'static TyKind` (`set`).
        unsafe { kind.load(Ordering::Acquire).as_ref() }
    }

    fn set(&self, i: u32, kind: &'static TyKind) {
        let of = match self.first.get(i as usize) {
            Some(of) => of,
            None => {
                let (block, start) = Self::block(i);
                let new = || (0..start).map(|_| AtomicPtr::default()).collect();
                &self.blocks[block].get_or_init(new)[(i - start) as usize]
            }
        };
        of.store(std::ptr::from_ref(kind).cast_mut(), Ordering::Release);
    }
}

struct Interner {
    /// How many types there are: their structures are in [`KINDS`].
    len: u32,
    index: HashMap<&'static TyKind, u32>,
    class_names: Vec<String>,
    /// The names of recursive type aliases (see [`Ty::reserve_recursive`]).
    recursive_names: HashMap<u32, String>,
}

fn interner() -> &'static RwLock<Interner> {
    static INTERNER: OnceLock<RwLock<Interner>> = OnceLock::new();
    INTERNER.get_or_init(|| {
        let mut index = HashMap::default();
        for (k, i) in PRIMITIVES.iter().zip(0..) {
            KINDS.set(i, k);
            index.insert(k, i);
        }
        RwLock::new(Interner {
            len: PRIMITIVES.len() as u32,
            index,
            class_names: Vec::new(),
            recursive_names: HashMap::default(),
        })
    })
}

impl Interner {
    /// Adds a type of structure `kind`.
    fn add(&mut self, kind: &'static TyKind) -> u32 {
        let i = self.len;
        KINDS.set(i, kind);
        self.len += 1;
        i
    }
}

/// The members of a union, or the one type that is none.
#[derive(Debug, Clone, Copy)]
pub enum Members {
    Union(&'static [Ty]),
    One([Ty; 1]),
}

impl Default for Members {
    fn default() -> Self {
        Self::Union(&[])
    }
}

impl std::ops::Deref for Members {
    type Target = [Ty];

    fn deref(&self) -> &[Ty] {
        match self {
            Self::Union(members) => members,
            Self::One(one) => one,
        }
    }
}

impl IntoIterator for Members {
    type Item = Ty;
    type IntoIter = MembersIter;

    fn into_iter(self) -> MembersIter {
        MembersIter {
            left: 0..self.len(),
            members: self,
        }
    }
}

impl<'a> IntoIterator for &'a Members {
    type Item = &'a Ty;
    type IntoIter = std::slice::Iter<'a, Ty>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// See [`Members`].
#[derive(Debug, Clone)]
pub struct MembersIter {
    members: Members,
    left: std::ops::Range<usize>,
}

impl Iterator for MembersIter {
    type Item = Ty;

    fn next(&mut self) -> Option<Ty> {
        self.left.next().map(|i| self.members[i])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.left.size_hint()
    }
}

impl DoubleEndedIterator for MembersIter {
    fn next_back(&mut self) -> Option<Ty> {
        self.left.next_back().map(|i| self.members[i])
    }
}

impl ExactSizeIterator for MembersIter {}

#[allow(non_upper_case_globals)]
impl Ty {
    pub const F64: Ty = Ty(0);
    pub const F32: Ty = Ty(1);
    pub const I32: Ty = Ty(2);
    pub const I64: Ty = Ty(3);
    pub const U8: Ty = Ty(4);
    pub const Bool: Ty = Ty(5);
    pub const Str: Ty = Ty(6);
    pub const Void: Ty = Ty(7);
    pub const Never: Ty = Ty(8);
    pub const Error: Ty = Ty(9);
    pub const Null: Ty = Ty(10);
    pub const Unknown: Ty = Ty(11);
    pub const Undefined: Ty = Ty(12);
    pub const AnyObject: Ty = Ty(13);
    pub const Any: Ty = Ty(14);
    pub const AnyFunction: Ty = Ty(15);

    /// Interns a type.
    pub fn intern(kind: TyKind) -> Ty {
        if let Some(&i) = interner().read().expect("type interner").index.get(&kind) {
            return Ty(i);
        }
        let mut w = interner().write().expect("type interner");
        if let Some(&i) = w.index.get(&kind) {
            return Ty(i);
        }
        let kind: &'static TyKind = Box::leak(Box::new(kind));
        let i = w.add(kind);
        w.index.insert(kind, i);
        Ty(i)
    }

    /// Reserves the handle of a recursive type alias (`type Json = ... |
    /// Json[]`) so its body can refer to it; [`Ty::define_recursive`] then
    /// gives it its structure. Until then it is an empty union. The type
    /// is written as `name`, and code that walks types structurally stops
    /// at it ([`Ty::is_recursive`]).
    pub fn reserve_recursive(name: &str) -> Ty {
        let mut w = interner().write().expect("type interner");
        static RESERVED: TyKind = TyKind::Union(Vec::new());
        let i = w.add(&RESERVED);
        w.recursive_names.insert(i, name.to_string());
        Ty(i)
    }

    /// Gives a reserved recursive alias the structure of `body`, a union
    /// (or an array of one), function or tuple whose members refer to it;
    /// returns `false` (leaving it empty) for any other body. Later unions of
    /// the same members are this type.
    pub fn define_recursive(self, body: Ty) -> bool {
        let kind = body.kind();
        let shape = match kind {
            // (`type A = string | A` refers to itself directly.)
            TyKind::Union(members) => !members.contains(&self),
            // `type A<T> = readonly (T | A<T>)[]`: an array of a union.
            TyKind::Array(e) | TyKind::ReadonlyArray(e) => {
                matches!(e.kind(), TyKind::Union(_))
            }
            // `type F = () => F | null`, `type L = [number, L | null]`.
            TyKind::Func(..) => true,
            TyKind::Object(_, kind) => kind.is_tuple(),
            // `type Tree = [string, ...Tree[]]`.
            TyKind::Ext(array, _) => array
                .elem()
                .is_some_and(|e| matches!(e.kind(), TyKind::Union(_))),
            _ => false,
        };
        if body == self || !shape {
            return false;
        }
        let mut w = interner().write().expect("type interner");
        KINDS.set(self.0, kind);
        w.index.insert(kind, self.0);
        true
    }

    /// A type of the structure of `body` that is another type, written as
    /// `name`.
    pub fn named(name: &str, body: Ty) -> Ty {
        let ty = Ty::reserve_recursive(name);
        KINDS.set(ty.0, body.kind());
        ty
    }

    /// Whether this is a recursive type alias.
    pub fn is_recursive(self) -> bool {
        interner()
            .read()
            .expect("type interner")
            .recursive_names
            .contains_key(&self.0)
    }

    pub fn array(elem: Ty) -> Ty {
        Ty::intern(TyKind::Array(elem))
    }

    /// `readonly elem[]`.
    pub fn readonly_array(elem: Ty) -> Ty {
        Ty::intern(TyKind::ReadonlyArray(elem))
    }

    /// Whether this is a `readonly T[]`.
    pub fn is_readonly_array(self) -> bool {
        match self.kind() {
            TyKind::ReadonlyArray(_) => true,
            TyKind::Ext(base, _) => matches!(base.kind(), TyKind::ReadonlyArray(_)),
            _ => false,
        }
    }

    /// `RegExpExecArray` (`exec`) or `RegExpMatchArray`.
    pub fn match_array(exec: bool) -> Ty {
        Ty::intern(TyKind::MatchArray(exec))
    }

    /// `TemplateStringsArray`.
    pub fn template_strings() -> Ty {
        Ty::intern(TyKind::TemplateStrings)
    }

    /// Some of the groups of a match.
    pub fn match_groups() -> Ty {
        Ty::intern(TyKind::MatchGroups)
    }

    /// Whether this is an array of the groups of a match.
    pub fn is_match(self) -> bool {
        matches!(self.kind(), TyKind::MatchArray(_) | TyKind::MatchGroups)
    }

    /// Creates the type of a newly declared class. Every call creates a
    /// distinct type, even for equal names.
    pub fn new_class(name: &str) -> Ty {
        let uid = {
            let mut w = interner().write().expect("type interner");
            w.class_names.push(name.to_string());
            ClassUid(w.class_names.len() as u32 - 1)
        };
        Ty::intern(TyKind::Class(uid))
    }

    /// Creates the type of a newly declared interface.
    pub fn new_interface(name: &str) -> Ty {
        let uid = {
            let mut w = interner().write().expect("type interner");
            w.class_names.push(name.to_string());
            ClassUid(w.class_names.len() as u32 - 1)
        };
        Ty::intern(TyKind::Interface(uid))
    }

    /// An object type with the given properties (any order).
    pub fn object(mut fields: Vec<(String, Ty)>) -> Ty {
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Ty::intern(TyKind::Object(fields, ObjectKind::Object))
    }

    /// The object type with properties `fields` of which those in `names`
    /// are optional (see [`ObjectKind::Optional`]).
    pub fn optional_object(mut fields: Vec<(String, Ty)>, names: &[String]) -> Ty {
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        let is = |f: &(String, Ty)| names.contains(&f.0);
        let first = (fields.iter().take(31).enumerate()).filter(|(_, f)| is(f));
        let mut bits = first.fold(0, |bits, (i, _)| bits | 1 << i);
        if fields.len() > 31 && fields[31..].iter().all(is) {
            bits |= 1 << 31;
        }
        let kind = match bits {
            0 => ObjectKind::Object,
            _ => ObjectKind::Optional(bits),
        };
        Ty::intern(TyKind::Object(fields, kind))
    }

    /// The tuple type `[A, B]` of the element types `elems` (at least one),
    /// whose tuples are arrays of values of any of these types, however those
    /// are represented (see [`Ty::tuple_array`]).
    pub fn tuple(elems: Vec<Ty>) -> Ty {
        let plain = Ty::tuple_of(elems.clone(), ObjectKind::Tuple);
        let none = |e: &Ty| matches!(*e, Ty::Error | Ty::Never | Ty::Void);
        if plain.tuple_array().is_some() || elems.iter().any(none) {
            return plain;
        }
        match Ty::union(elems.iter().copied()).is_reference() {
            true => Ty::tuple_of(elems, ObjectKind::ArrayTuple),
            false => plain,
        }
    }

    /// The tuple type of `elems` of which those from `required` on may be
    /// missing (their types have `undefined`).
    pub fn optional_tuple(elems: Vec<Ty>, required: usize) -> Ty {
        if required >= elems.len() || elems.contains(&Ty::Error) {
            return Ty::tuple(elems);
        }
        Ty::tuple_of(elems, ObjectKind::OptionalTuple(required as u32))
    }

    /// How many elements a value of this tuple type has at least.
    pub fn tuple_required(self) -> Option<usize> {
        let elems = self.tuple_fields()?.len();
        Some(match self.kind() {
            TyKind::Object(_, ObjectKind::OptionalTuple(n)) => *n as usize,
            _ => elems,
        })
    }

    fn tuple_of(elems: Vec<Ty>, kind: ObjectKind) -> Ty {
        let elems = elems.into_iter().enumerate();
        let mut fields: Vec<(String, Ty)> = elems.map(|(i, t)| (i.to_string(), t)).collect();
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Ty::intern(TyKind::Object(fields, kind))
    }

    /// An object type with `fields`, made of those of this one: a tuple type
    /// when this is one and they are of all of its elements.
    pub fn object_like(self, fields: Vec<(String, Ty)>) -> Ty {
        match self.tuple_fields() {
            Some(elems) if elems.len() == fields.len() => {
                let of = |i: usize| {
                    let name = i.to_string();
                    fields.iter().find(|f| f.0 == name).map(|f| f.1)
                };
                match (0..elems.len()).map(of).collect() {
                    Some(elems) => match self.kind() {
                        TyKind::Object(_, ObjectKind::OptionalTuple(n)) => {
                            Ty::optional_tuple(elems, *n as usize)
                        }
                        _ => Ty::tuple(elems),
                    },
                    None => Ty::object(fields),
                }
            }
            _ => Ty::object(fields),
        }
    }

    /// `base & { fields }` for class type `base` (see [`TyKind::Ext`]).
    pub fn ext(base: Ty, mut fields: Vec<(String, Ty)>) -> Ty {
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        Ty::intern(TyKind::Ext(base, fields))
    }

    /// The class type and extra properties of a [`TyKind::Ext`] type.
    pub fn ext_parts(self) -> Option<(Ty, Vec<(String, Ty)>)> {
        match self.kind() {
            TyKind::Ext(base, fields) => Some((*base, fields.clone())),
            _ => None,
        }
    }

    /// The class type of a [`TyKind::Ext`] type, or the type itself.
    pub fn without_ext(self) -> Ty {
        match self.kind() {
            TyKind::Ext(base, _) => *base,
            _ => self,
        }
    }

    /// The handle as a number, for passing a type through code that does
    /// not know `Ty` (see `TypeExpr::Internal`).
    pub fn to_raw(self) -> u32 {
        self.0
    }

    /// A handle from [`Ty::to_raw`].
    pub fn from_raw(raw: u32) -> Ty {
        Ty(raw)
    }

    pub fn func(params: Vec<Ty>, ret: Ty) -> Ty {
        Ty::intern(TyKind::Func(params, ret, false))
    }

    /// A function type whose last parameter is a rest parameter.
    pub fn func_rest(params: Vec<Ty>, ret: Ty, rest: bool) -> Ty {
        Ty::intern(TyKind::Func(params, ret, rest))
    }

    /// Whether this is a function type with a rest parameter.
    pub fn has_rest(self) -> bool {
        matches!(self.kind(), TyKind::Func(_, _, true))
    }

    /// The literal type of `values` (one base); `boolean` for both
    /// booleans.
    pub fn literal(base: Ty, mut values: Vec<Lit>) -> Ty {
        values.sort();
        values.dedup();
        if values.is_empty() {
            return Ty::Never;
        }
        if base == Ty::Bool && values.len() == 2 {
            return Ty::Bool;
        }
        Ty::intern(TyKind::Literal(base, values))
    }

    /// The literal type of one value.
    pub fn lit(value: Lit) -> Ty {
        Ty::literal(value.base(), vec![value])
    }

    /// The base and values of a literal type.
    pub fn literals(self) -> Option<(Ty, Vec<Lit>)> {
        match self.kind() {
            TyKind::Literal(base, values) => Some((*base, values.clone())),
            _ => None,
        }
    }

    /// The base of a literal type (its representation), or the type
    /// itself.
    pub fn repr(self) -> Ty {
        match self.kind() {
            TyKind::Literal(base, _) => *base,
            _ => self,
        }
    }

    /// The type with literal types (also in a union) replaced by their
    /// bases, as for a mutable variable initialized with a value of it.
    pub fn widened(self) -> Ty {
        match self.kind() {
            TyKind::Literal(base, _) => *base,
            TyKind::Union(members) => Ty::union(members.iter().map(|m| m.widened())),
            _ => self,
        }
    }

    /// Whether this literal type is assignable to `to` without a
    /// conversion: `to` is its base or a literal type of the same base with
    /// all of its values.
    pub fn lit_within(self, to: Ty) -> bool {
        let TyKind::Literal(base, values) = self.kind() else {
            return false;
        };
        if to == *base {
            return true;
        }
        match to.kind() {
            // (Both sorted.)
            TyKind::Literal(b, all) => {
                b == base && values.iter().all(|v| all.binary_search(v).is_ok())
            }
            _ => false,
        }
    }

    /// Whether values of this type are values of `to` with the same
    /// representation, differing only in literal types (`"a" | null` is
    /// within `string | null`); for covariant fields.
    pub fn within(self, to: Ty) -> bool {
        if self == to {
            return true;
        }
        if self.widened() != to.widened() {
            return false;
        }
        to.with_members(|want| {
            self.with_members(|have| {
                have.iter()
                    .all(|m| want.contains(m) || want.iter().any(|w| m.lit_within(*w)))
            })
        })
    }

    /// Whether an array of this type holds numbers or booleans as they are.
    pub fn is_prim_elem(self) -> bool {
        matches!(self.repr(), Ty::F64 | Ty::Bool)
    }

    /// Whether this is a type with numbers or booleans whose values are
    /// references: a `number[]` or `boolean[]` may be used as an array of it
    /// (see [`crate::hir::ViewFns`]).
    pub fn holds_prims(self) -> bool {
        self.is_dynamic()
            || (self.is_union()
                && self.is_reference()
                && self.members().into_iter().any(Self::is_prim_elem))
    }

    /// Whether this is a literal type.
    pub fn is_literal(self) -> bool {
        matches!(self.kind(), TyKind::Literal(..))
    }

    /// The union of `members` (flattened and deduplicated; literal types
    /// of one base merged, and absorbed by the base); a single member is
    /// returned as it is.
    pub fn union(members: impl IntoIterator<Item = Ty>) -> Ty {
        let mut members = members.into_iter().peekable();
        let Some(first) = members.next() else {
            return Ty::Never;
        };
        if members.peek().is_none() && !first.is_union() {
            return first;
        }
        let mut flat: Vec<Ty> = Vec::new();
        for m in std::iter::once(first).chain(members) {
            match m.kind() {
                // (An empty union is a recursive alias not defined yet,
                // which stays a member.)
                TyKind::Union(inner) if !inner.is_empty() => flat.extend(inner),
                _ => flat.push(m),
            }
        }
        let (mut literals, mut ext) = (false, false);
        for t in &flat {
            match t.kind() {
                TyKind::Literal(..) => literals = true,
                TyKind::Ext(..) => ext = true,
                _ => {}
            }
        }
        if literals {
            let mut sets: Vec<(Ty, Vec<Lit>)> = Vec::new();
            flat.retain(|t| match t.literals() {
                Some((base, values)) => {
                    match sets.iter_mut().find(|(b, _)| *b == base) {
                        Some((_, v)) => v.extend(values),
                        None => sets.push((base, values)),
                    }
                    false
                }
                None => true,
            });
            for (base, values) in sets {
                if !flat.contains(&base) {
                    flat.push(Ty::literal(base, values));
                }
            }
        }
        if flat.contains(&Ty::Error) {
            return Ty::Error;
        }
        // As in TypeScript, `any` and `unknown` absorb the other members.
        if flat.contains(&Ty::Any) {
            return Ty::Any;
        }
        if flat.contains(&Ty::Unknown) {
            return Ty::Unknown;
        }
        flat.retain(|t| *t != Ty::Never);
        if ext {
            Ty::merge_fixed(&mut flat);
        }
        flat.sort_by_key(|t| t.0);
        flat.dedup();
        match flat.len() {
            0 => Ty::Never,
            1 => flat[0],
            _ => Ty::intern(TyKind::Union(flat)),
        }
    }

    /// Makes those of `types` that are one array type but for the types of
    /// their fixed elements one: `[A, ...T[]] | [B, ...T[]]` is `[A | B,
    /// ...T[]]`, and with `T[]` just that, so that it is used as an array.
    fn merge_fixed(types: &mut Vec<Ty>) {
        let positional = |t: &Ty| match t.array_ext() {
            Some((_, fields)) => {
                (fields.iter()).all(|f| f.0 == REST || f.0.parse::<usize>().is_ok())
            }
            None => t.elem().is_some(),
        };
        let mut i = 0;
        while i < types.len() {
            let base = types[i].without_ext();
            let alike = |t: &Ty| t.without_ext() == base && positional(t);
            let same: Vec<Ty> = types.iter().copied().filter(alike).collect();
            if same.len() > 1 && same.iter().any(|&t| t != same[0]) {
                types.retain(|t| !alike(t));
                types.insert(i.min(types.len()), Ty::with_fixed_of(base, &same));
            }
            i += 1;
        }
    }

    /// The array type `base` with the fixed elements that all of `types`, of
    /// that array type, have.
    fn with_fixed_of(base: Ty, types: &[Ty]) -> Ty {
        let n = types.iter().map(|t| t.fixed_elems()).min().unwrap_or(0);
        let common = base.elem().unwrap_or(Ty::Error);
        let of =
            |f: &dyn Fn(Ty) -> Option<Ty>| Ty::union(types.iter().map(|&t| f(t).unwrap_or(common)));
        let fixed = (0..n).map(|i| (i.to_string(), of(&|t| t.fixed_elem(i))));
        let mut fields: Vec<(String, Ty)> = fixed.collect();
        if fields.iter().all(|f| f.1 == common) {
            return base;
        }
        let rest = of(&|t| t.rest_elem(n));
        if rest != common {
            fields.push((REST.to_string(), rest));
        }
        Ty::ext(base, fields)
    }

    /// The members of a union, or the type itself.
    pub fn members(self) -> Members {
        match self.kind() {
            TyKind::Union(m) => Members::Union(m),
            _ => Members::One([self]),
        }
    }

    /// Whether `m` is one of [`Ty::members`].
    pub fn has_member(self, m: Ty) -> bool {
        match self.kind() {
            TyKind::Union(ms) => ms.contains(&m),
            _ => self == m,
        }
    }

    /// This union with the members of the recursive aliases among its
    /// members spread in (`M | null` built while `M` was being defined, in
    /// `type M = ... | { sub?: (M | null)[] }`); other types as they are.
    pub fn flat(self) -> Ty {
        match self.kind() {
            TyKind::Union(ms)
                if ms
                    .iter()
                    .any(|m| matches!(m.kind(), TyKind::Union(inner) if !inner.is_empty())) =>
            {
                Ty::union(ms.iter().copied())
            }
            _ => self,
        }
    }

    pub fn is_union(self) -> bool {
        matches!(self.kind(), TyKind::Union(_))
    }

    /// Whether `null` or `undefined` is a value of this type.
    pub fn is_nullable(self) -> bool {
        self == Ty::Unknown
            || self == Ty::Any
            || self.with_members(|m| m.iter().any(|t| t.is_nullish()))
    }

    /// Whether this is `null` or `undefined`.
    pub fn is_nullish(self) -> bool {
        self == Ty::Null || self == Ty::Undefined
    }

    /// The type without `null` and `undefined` (`NonNullable<T>`).
    pub fn non_null(self) -> Ty {
        if self.is_dynamic() {
            return self;
        }
        // (Without them, and with no recursive alias among its members to
        // spread in, it is the union it already is.)
        let as_is = self.with_members(|m| {
            !m.iter()
                .any(|t| t.is_nullish() || matches!(t.kind(), TyKind::Union(_)))
        });
        if as_is && !matches!(self.kind(), TyKind::Union(m) if m.is_empty()) {
            return self;
        }
        self.with_members(|m| Ty::union(m.iter().copied().filter(|t| !t.is_nullish())))
    }

    /// The nullish members of this type (`never` when there are none).
    pub fn nullish_part(self) -> Ty {
        Ty::union(self.members().into_iter().filter(|t| t.is_nullish()))
    }

    /// `RegExpIndicesArray`: array of `[number, number] | undefined` with
    /// `.groups` in the array's extra reference.
    pub fn match_indices(elem: Ty) -> Ty {
        Ty::intern(TyKind::MatchIndices(elem))
    }

    /// `Record<string, T>`.
    pub fn dict(value: Ty) -> Ty {
        Ty::intern(TyKind::Dict(value))
    }

    /// The value type of a dictionary type.
    pub fn dict_value(self) -> Option<Ty> {
        match self.kind() {
            TyKind::Dict(v) => Some(*v),
            _ => None,
        }
    }

    /// `unknown` or `object`: a boxed value of any (non-primitive) type
    /// (read through narrowing or reflection).
    pub fn is_dynamic(self) -> bool {
        matches!(
            self,
            Ty::Unknown | Ty::AnyObject | Ty::AnyFunction | Ty::Any
        )
    }

    /// The type without `remove`'s members.
    pub fn without(self, remove: Ty) -> Ty {
        if self.is_dynamic() {
            return self;
        }
        let r = remove.members();
        Ty::union(self.members().into_iter().filter(|t| !r.contains(t)))
    }

    /// Parameters and return type of a function type.
    pub fn signature(self) -> Option<(&'static [Ty], Ty)> {
        match self.kind() {
            TyKind::Func(p, r, _) => Some((p, *r)),
            _ => None,
        }
    }

    /// Whether compatibility with this type is structural (interfaces and
    /// object types).
    pub fn is_structural(self) -> bool {
        matches!(self.kind(), TyKind::Interface(_) | TyKind::Object(..))
    }

    /// The class of a class type.
    pub fn class(self) -> Option<ClassUid> {
        match self.kind() {
            TyKind::Class(c) => Some(*c),
            TyKind::Ext(base, _) => base.class(),
            _ => None,
        }
    }

    /// The structure of this type.
    #[inline(always)]
    pub fn kind(self) -> &'static TyKind {
        match KINDS.in_first(self.0) {
            Some(kind) => kind,
            None => self.kind_elsewhere(),
        }
    }

    /// [`Ty::kind`] of a type that is not in the first table.
    #[cold]
    #[inline(never)]
    fn kind_elsewhere(self) -> &'static TyKind {
        KINDS.get(self.0).unwrap_or_else(|| {
            // (A primitive type, before any other was made.)
            interner();
            KINDS.get(self.0).expect("the structure of a type")
        })
    }

    /// The members of a union, or the type itself, without copying them.
    fn with_members<R>(self, f: impl FnOnce(&[Ty]) -> R) -> R {
        match self.kind() {
            TyKind::Union(m) => f(m),
            _ => f(&[self]),
        }
    }

    /// The element type of an array type.
    #[inline]
    pub fn elem(self) -> Option<Ty> {
        match self.kind() {
            TyKind::Array(e) | TyKind::ReadonlyArray(e) => Some(*e),
            TyKind::MatchArray(_)
            | TyKind::MatchGroups
            | TyKind::MatchIndices(_)
            | TyKind::TemplateStrings
            | TyKind::Ext(..) => self.rare_elem(),
            _ => None,
        }
    }

    /// [`Ty::elem`] of the less common arrays. (On its own: that is asked
    /// everywhere, and inlined.)
    #[cold]
    #[inline(never)]
    fn rare_elem(self) -> Option<Ty> {
        match self.kind() {
            TyKind::MatchArray(_) | TyKind::MatchGroups => {
                Some(Ty::union([Ty::Str, Ty::Undefined]))
            }
            TyKind::MatchIndices(e) => Some(*e),
            TyKind::TemplateStrings => Some(Ty::Str),
            TyKind::Ext(base, _) => base.elem(),
            _ => None,
        }
    }

    /// The array type and the properties of a [`TyKind::Ext`] type of an
    /// array: `T[] & { p?: U }`, or `[A, ...T[]]` with its fixed elements.
    #[inline]
    pub fn array_ext(self) -> Option<(Ty, &'static [(String, Ty)])> {
        match self.kind() {
            TyKind::Ext(base, fields) if base.elem().is_some() => Some((*base, fields)),
            _ => None,
        }
    }

    /// Whether this is a [`TyKind::Ext`] type or a union with one.
    #[inline]
    pub fn has_ext(self) -> bool {
        match self.kind() {
            TyKind::Ext(..) => true,
            TyKind::Union(m) => m.iter().any(|t| matches!(t.kind(), TyKind::Ext(..))),
            _ => false,
        }
    }

    /// The type of the element at `i` that an array of this type always has
    /// (`A` of `[A, ...T[]]`).
    pub fn fixed_elem(self, i: usize) -> Option<Ty> {
        let (_, fields) = self.array_ext()?;
        fields.iter().find(|f| f.0.parse() == Ok(i)).map(|f| f.1)
    }

    /// The type of the elements of this array type from `from` on: `T` of
    /// `[A, ...T[]]` where that is less than the array's own (`A | T`), with
    /// the types of fixed elements that are among them.
    pub fn rest_elem(self, from: usize) -> Option<Ty> {
        let (_, fields) = self.array_ext()?;
        let rest = fields.iter().find(|f| f.0 == REST)?.1;
        let fixed = (from..).map_while(|i| self.fixed_elem(i));
        Some(Ty::union(fixed.chain([rest])))
    }

    /// How many elements [`Ty::fixed_elem`] gives: those from the first on.
    pub fn fixed_elems(self) -> usize {
        (0..).take_while(|&i| self.fixed_elem(i).is_some()).count()
    }

    /// The element type of `T[]` and `readonly T[]`: arrays that are nothing
    /// more.
    pub fn array_elem(self) -> Option<Ty> {
        match self.kind() {
            TyKind::Array(e) | TyKind::ReadonlyArray(e) => Some(*e),
            _ => None,
        }
    }

    /// The element types of a tuple type `[A, B]` (its fields are `"0"` ..
    /// `"n-1"`, `n > 0`; not those of an object type `{ 0: A }`).
    pub fn tuple_fields(self) -> Option<Vec<Ty>> {
        let TyKind::Object(fields, kind) = self.kind() else {
            return None;
        };
        if !kind.is_tuple() {
            return None;
        }
        // (Most are in order.)
        let is = |f: &(String, Ty), i: usize| f.0.parse() == Ok(i);
        let elem = |i: usize| {
            let found = Some(&fields[i]).filter(|f| is(f, i));
            let found = found.or_else(|| fields.iter().find(|f| is(f, i)));
            found.map(|f| f.1)
        };
        (0..fields.len()).map(elem).collect()
    }

    /// Whether this is a tuple type.
    pub fn is_tuple(self) -> bool {
        matches!(self.kind(), TyKind::Object(_, kind) if kind.is_tuple())
    }

    /// The array type a tuple type is stored as at run time: a tuple whose
    /// elements share one representation (all references, or all of one
    /// numeric type or `boolean`) is an array of the union of its element
    /// types, so that it is also used as an array without a copy (as in
    /// JavaScript, where a tuple is an array). Others are arrays of the
    /// union too, with their numbers and booleans boxed
    /// ([`ObjectKind::ArrayTuple`]); only those of numeric types without a
    /// common representation (`[f64, i32]`) are objects with fields `0`,
    /// `1`, ...
    pub fn tuple_array(self) -> Option<Ty> {
        let elems = self.tuple_fields()?;
        if matches!(self.kind(), TyKind::Object(_, kind) if kind.is_array_tuple()) {
            return Some(Ty::array(Ty::union(elems)));
        }
        if elems
            .iter()
            .any(|e| matches!(*e, Ty::Error | Ty::Never | Ty::Void))
        {
            return None;
        }
        let first = elems[0];
        let shared = if first.is_reference() {
            elems.iter().all(|e| e.is_reference())
        } else {
            elems
                .iter()
                .all(|e| !e.is_reference() && e.repr() == first.repr())
        };
        shared.then(|| Ty::array(Ty::union(elems)))
    }

    /// Whether this is a numeric type (or numeric literal type).
    pub fn is_numeric(self) -> bool {
        matches!(self.repr(), Ty::F64 | Ty::F32 | Ty::I32 | Ty::I64 | Ty::U8)
    }

    pub fn is_integer(self) -> bool {
        matches!(self, Ty::I32 | Ty::I64 | Ty::U8)
    }

    pub fn is_float(self) -> bool {
        matches!(self.repr(), Ty::F64 | Ty::F32)
    }

    /// Whether values of this type are references to heap objects.
    pub fn is_reference(self) -> bool {
        self.repr() == Ty::Str
            || self.is_nullish()
            || self.is_dynamic()
            || matches!(
                self.kind(),
                TyKind::Array(_)
                    | TyKind::ReadonlyArray(_)
                    | TyKind::MatchArray(_)
                    | TyKind::MatchGroups
                    | TyKind::MatchIndices(_)
                    | TyKind::TemplateStrings
                    | TyKind::Dict(_)
                    | TyKind::Class(_)
                    | TyKind::Ext(..)
                    | TyKind::Interface(_)
                    | TyKind::Object(..)
                    | TyKind::Func(..)
                    | TyKind::Union(_)
            )
    }

    /// Whether a slot of this type can also hold `undefined` and `null` at
    /// run time (TypeScript's types are not sound: `xs[i]`, `x!`, ...):
    /// every type but the integer extensions and `f32`.
    pub fn holds_missing(self) -> bool {
        self.is_reference() || matches!(self.repr(), Ty::F64 | Ty::Bool)
    }

    /// Whether values of this type can be stored in variables, passed and
    /// returned.
    pub fn is_value(self) -> bool {
        !matches!(self, Ty::Void | Ty::Never)
    }

    /// Whether `self` converts to `to` implicitly and without loss
    /// (design doc 1.3).
    pub fn widens_to(self, to: Ty) -> bool {
        matches!(
            (self, to),
            (Ty::U8, Ty::I32)
                | (Ty::U8, Ty::I64)
                | (Ty::U8, Ty::F32)
                | (Ty::U8, Ty::F64)
                | (Ty::I32, Ty::I64)
                | (Ty::I32, Ty::F64)
                | (Ty::F32, Ty::F64)
        )
    }

    const MAX_NAME_BYTES: usize = 512;
    const MAX_NAME_DEPTH: usize = 16;

    /// The name written in source code, shortened for large types.
    pub fn name(self) -> String {
        self.to_string()
    }

    /// Generic instances can themselves be arguments to another instance.
    /// Bound their names before storing them, sharing the budget across
    /// all arguments.
    pub(crate) fn instance_name(base: &str, args: &[Ty]) -> String {
        let mut name = TypeName::new();
        let _ = name.write_instance(base, args);
        name.as_str().to_owned()
    }

    /// Stop before expanding a shared type once for every path to it.
    /// A depth limit also bounds recursion through arrays, whose brackets
    /// are written after their elements.
    fn write_name(self, f: &mut TypeName, depth: usize) -> fmt::Result {
        if let Some(name) = interner()
            .read()
            .expect("type interner")
            .recursive_names
            .get(&self.0)
        {
            return f.write_str(name);
        }
        if depth == Self::MAX_NAME_DEPTH {
            return f.write_str("...");
        }
        let child = |t: Ty, out: &mut TypeName| t.write_name(out, depth + 1);
        match self.kind() {
            TyKind::F64 => f.write_str("number"),
            TyKind::F32 => f.write_str("f32"),
            TyKind::I32 => f.write_str("i32"),
            TyKind::I64 => f.write_str("i64"),
            TyKind::U8 => f.write_str("u8"),
            TyKind::Bool => f.write_str("boolean"),
            TyKind::Str => f.write_str("string"),
            TyKind::Void => f.write_str("void"),
            TyKind::Never => f.write_str("never"),
            TyKind::Error => f.write_str("{error}"),
            TyKind::Dict(v) => {
                f.write_str("Record<string, ")?;
                child(*v, f)?;
                f.write_str(">")
            }
            TyKind::Unknown => f.write_str("unknown"),
            TyKind::Any => f.write_str("any"),
            TyKind::AnyObject => f.write_str("object"),
            TyKind::AnyFunction => f.write_str("Function"),
            TyKind::MatchArray(true) => f.write_str("RegExpExecArray"),
            TyKind::MatchArray(false) => f.write_str("RegExpMatchArray"),
            TyKind::MatchGroups => f.write_str("string[]"),
            TyKind::MatchIndices(_) => f.write_str("RegExpIndicesArray"),
            TyKind::TemplateStrings => f.write_str("TemplateStringsArray"),
            TyKind::Array(e) | TyKind::ReadonlyArray(e) => {
                let ro = if matches!(self.kind(), TyKind::ReadonlyArray(_)) {
                    "readonly "
                } else {
                    ""
                };
                // (A union, a function type or several literals in
                // parentheses.)
                let compound = match e.kind() {
                    _ if e.is_recursive() => false,
                    TyKind::Union(_) | TyKind::Func(..) => true,
                    TyKind::Literal(_, values) => values.len() > 1,
                    _ => false,
                };
                f.write_str(ro)?;
                if compound {
                    f.write_str("(")?;
                }
                child(*e, f)?;
                f.write_str(if compound { ")[]" } else { "[]" })
            }
            TyKind::Class(c) | TyKind::Interface(c) => {
                let types = interner().read().expect("type interner");
                f.write_str(&types.class_names[c.0 as usize])
            }
            TyKind::Ext(base, fields) => {
                let fixed = self.fixed_elems();
                if fixed == 0 {
                    child(*base, f)?;
                    f.write_str(" & ")?;
                    return child(Ty::object(fields.clone()), f);
                }
                // (`[A, ...T[]]`.)
                if base.is_readonly_array() {
                    f.write_str("readonly ")?;
                }
                f.write_str("[")?;
                for elem in (0..fixed).filter_map(|i| self.fixed_elem(i)) {
                    child(elem, f)?;
                    f.write_str(", ")?;
                }
                let rest = self.rest_elem(fixed).or(base.elem());
                f.write_str("...")?;
                child(Ty::array(rest.unwrap_or(Ty::Error)), f)?;
                f.write_str("]")?;
                let named = |n: &str| n != REST && n.parse::<usize>().is_err();
                let named: Vec<_> = fields.iter().filter(|x| named(&x.0)).cloned().collect();
                match named.is_empty() {
                    true => Ok(()),
                    false => {
                        f.write_str(" & ")?;
                        child(Ty::object(named), f)
                    }
                }
            }
            TyKind::Func(params, ret, rest) => {
                f.write_str("(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    if *rest && i + 1 == params.len() {
                        f.write_str("...")?;
                    }
                    child(*p, f)?;
                }
                f.write_str(") => ")?;
                child(*ret, f)
            }
            TyKind::Null => f.write_str("null"),
            TyKind::Undefined => f.write_str("undefined"),
            TyKind::Literal(_, values) => {
                for (i, v) in values.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{v}")?;
                }
                Ok(())
            }
            TyKind::Union(members) => {
                let mut members = members.clone();
                // `null` and `undefined` are written last, as in TypeScript.
                members.sort_by_key(|m| match *m {
                    Ty::Null => 1,
                    Ty::Undefined => 2,
                    _ => 0,
                });
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    if matches!(m.kind(), TyKind::Func(..)) {
                        f.write_str("(")?;
                        child(*m, f)?;
                        f.write_str(")")?;
                    } else {
                        child(*m, f)?;
                    }
                }
                Ok(())
            }
            TyKind::Object(_, kind) if kind.is_tuple() => {
                f.write_str("[")?;
                for (i, ty) in self.tuple_fields().unwrap_or_default().iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    match kind {
                        ObjectKind::OptionalTuple(n) if i >= *n as usize => {
                            f.write_str("(")?;
                            child(*ty, f)?;
                            f.write_str(")?")?;
                        }
                        _ => child(*ty, f)?,
                    }
                }
                f.write_str("]")
            }
            TyKind::Object(fields, _) => {
                f.write_str("{ ")?;
                for (i, (name, ty)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{name}: ")?;
                    child(*ty, f)?;
                }
                f.write_str(" }")
            }
        }
    }
}

/// All parts of a type, including the text of literals, share one budget.
/// Returning an error stops the traversal as soon as the name is full.
struct TypeName {
    bytes: [u8; Ty::MAX_NAME_BYTES],
    len: usize,
}

impl TypeName {
    fn new() -> Self {
        Self {
            bytes: [0; Ty::MAX_NAME_BYTES],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..self.len]).expect("type name is UTF-8")
    }

    fn push(&mut self, s: &str) {
        self.bytes[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
    }

    fn write_instance(&mut self, base: &str, args: &[Ty]) -> fmt::Result {
        write!(self, "{base}<")?;
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                self.write_str(", ")?;
            }
            arg.write_name(self, 0)?;
        }
        self.write_str(">")
    }
}

impl fmt::Write for TypeName {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let left = self.bytes.len() - self.len;
        if s.len() <= left {
            self.push(s);
            return Ok(());
        }
        self.push(&s[..s.floor_char_boundary(left)]);
        self.len = self.as_str().floor_char_boundary(Ty::MAX_NAME_BYTES - 3);
        self.push("...");
        Err(fmt::Error)
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut name = TypeName::new();
        // The only error this writer returns is that the name is full.
        let _ = self.write_name(&mut name, 0);
        f.write_str(name.as_str())
    }
}

impl fmt::Debug for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ty({self})")
    }
}

/// Types as data, to write to a file: each once, referring to others by
/// index (a recursive alias is reached again from itself).
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct TypeTable {
    defs: Vec<TyDef>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct TyDef {
    /// The name of a recursive alias.
    recursive: Option<String>,
    shape: Shape,
}

/// [`TyKind`], its types as indices.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
enum Shape {
    /// One of [`PRIMITIVES`].
    Primitive(u32),
    Array(u32),
    MatchArray(bool),
    MatchGroups,
    MatchIndices(u32),
    TemplateStrings,
    Class(String),
    Interface(String),
    Object(Vec<(String, u32)>, ObjectKind),
    /// (And whether they are stored as arrays whatever their elements.)
    Tuple(Vec<u32>, ObjectKind),
    Ext(u32, Vec<(String, u32)>),
    Func(Vec<u32>, u32, bool),
    Dict(u32),
    Union(Vec<u32>),
    Literal(u32, Vec<Lit>),
}

impl TypeTable {
    /// The table of `types` and those they are made of, and the indices of
    /// `types` in it.
    pub fn new(types: impl IntoIterator<Item = Ty>) -> (Self, Vec<u32>) {
        let mut seen: HashMap<Ty, u32> = HashMap::default();
        let mut order: Vec<Ty> = Vec::new();
        let roots = types
            .into_iter()
            .map(|t| place(t, &mut seen, &mut order))
            .collect();
        let mut defs = Vec::new();
        while let Some(&ty) = order.get(defs.len()) {
            let mut at = |t: &Ty| place(*t, &mut seen, &mut order);
            let named = |uid: &ClassUid| {
                interner().read().expect("type interner").class_names[uid.0 as usize].clone()
            };
            let shape = match ty.kind() {
                _ if (ty.0 as usize) < PRIMITIVES.len() => Shape::Primitive(ty.0),
                // (Only read or not makes no difference at run time.)
                TyKind::Array(e) | TyKind::ReadonlyArray(e) => Shape::Array(at(e)),
                TyKind::MatchArray(exec) => Shape::MatchArray(*exec),
                TyKind::MatchGroups => Shape::MatchGroups,
                TyKind::MatchIndices(e) => Shape::MatchIndices(at(e)),
                TyKind::TemplateStrings => Shape::TemplateStrings,
                TyKind::Class(uid) => Shape::Class(named(uid)),
                TyKind::Interface(uid) => Shape::Interface(named(uid)),
                TyKind::Object(_, kind) if kind.is_tuple() => {
                    let elems = ty.tuple_fields().unwrap_or_default();
                    Shape::Tuple(elems.iter().map(at).collect(), *kind)
                }
                TyKind::Object(fields, kind) => Shape::Object(
                    fields.iter().map(|(n, t)| (n.clone(), at(t))).collect(),
                    *kind,
                ),
                TyKind::Ext(base, fields) => {
                    let base = at(base);
                    Shape::Ext(
                        base,
                        fields.iter().map(|(n, t)| (n.clone(), at(t))).collect(),
                    )
                }
                TyKind::Func(params, ret, rest) => {
                    let ret = at(ret);
                    Shape::Func(params.iter().map(at).collect(), ret, *rest)
                }
                TyKind::Dict(v) => Shape::Dict(at(v)),
                TyKind::Union(members) => Shape::Union(members.iter().map(at).collect()),
                TyKind::Literal(base, values) => Shape::Literal(at(base), values.clone()),
                kind => unreachable!("a primitive type: {kind:?}"),
            };
            let recursive = interner()
                .read()
                .expect("type interner")
                .recursive_names
                .get(&ty.0)
                .cloned();
            defs.push(TyDef { recursive, shape });
        }
        (Self { defs }, roots)
    }

    /// The types at `indices`. A class is `class` of its name, or a new
    /// one; so is each interface. `None` for an index out of range.
    pub fn types(
        &self,
        indices: impl IntoIterator<Item = u32>,
        class: &dyn Fn(&str) -> Option<Ty>,
    ) -> Option<Vec<Ty>> {
        let mut made = vec![None; self.defs.len()];
        indices
            .into_iter()
            .map(|i| self.make(i, &mut made, class))
            .collect()
    }

    fn make(
        &self,
        i: u32,
        made: &mut [Option<Ty>],
        class: &dyn Fn(&str) -> Option<Ty>,
    ) -> Option<Ty> {
        if let Some(t) = *made.get(i as usize)? {
            return Some(t);
        }
        let def = &self.defs[i as usize];
        let alias = def.recursive.as_deref().map(Ty::reserve_recursive);
        made[i as usize] = alias;
        let mut at = |i: u32| self.make(i, made, class);
        let all = |list: &[u32], at: &mut dyn FnMut(u32) -> Option<Ty>| {
            list.iter().map(|&i| at(i)).collect::<Option<Vec<_>>>()
        };
        let fields = |list: &[(String, u32)], at: &mut dyn FnMut(u32) -> Option<Ty>| {
            list.iter()
                .map(|(n, i)| Some((n.clone(), at(*i)?)))
                .collect::<Option<Vec<_>>>()
        };
        let ty = match &def.shape {
            Shape::Primitive(i) => Ty(((*i as usize) < PRIMITIVES.len()).then_some(*i)?),
            Shape::Array(e) => Ty::array(at(*e)?),
            Shape::MatchArray(exec) => Ty::match_array(*exec),
            Shape::MatchGroups => Ty::match_groups(),
            Shape::MatchIndices(e) => Ty::match_indices(at(*e)?),
            Shape::TemplateStrings => Ty::template_strings(),
            Shape::Class(name) => class(name).unwrap_or_else(|| Ty::new_class(name)),
            Shape::Interface(name) => Ty::new_interface(name),
            Shape::Object(list, kind) => Ty::intern(TyKind::Object(fields(list, &mut at)?, *kind)),
            Shape::Tuple(elems, kind) => Ty::tuple_of(all(elems, &mut at)?, *kind),
            Shape::Ext(base, list) => Ty::ext(at(*base)?, fields(list, &mut at)?),
            Shape::Func(params, ret, rest) => {
                Ty::func_rest(all(params, &mut at)?, at(*ret)?, *rest)
            }
            Shape::Dict(v) => Ty::intern(TyKind::Dict(at(*v)?)),
            Shape::Union(members) => Ty::union(all(members, &mut at)?),
            Shape::Literal(base, values) => Ty::literal(at(*base)?, values.clone()),
        };
        let ty = match alias {
            Some(alias) => {
                alias.define_recursive(ty);
                alias
            }
            None => ty,
        };
        made[i as usize] = Some(ty);
        Some(ty)
    }
}

/// The index of `t` in the table being made, which will describe it.
fn place(t: Ty, seen: &mut HashMap<Ty, u32>, order: &mut Vec<Ty>) -> u32 {
    *seen.entry(t).or_insert_with(|| {
        order.push(t);
        order.len() as u32 - 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_type_has_its_place() {
        let first = Kinds::FIRST;
        assert_eq!(Kinds::block(first), (0, first));
        assert_eq!(Kinds::block(2 * first - 1), (0, first));
        assert_eq!(Kinds::block(2 * first), (1, 2 * first));
        assert_eq!(Kinds::block(4 * first - 1), (1, 2 * first));
        // (As many as there are before it, so up to the last handle.)
        assert_eq!(Kinds::block(u32::MAX), (KINDS.blocks.len() - 1, 1 << 31));
    }

    #[test]
    fn tables_give_the_types_back() {
        let json = Ty::reserve_recursive("Json");
        assert!(json.define_recursive(Ty::union(vec![
            Ty::Str,
            Ty::array(json),
            Ty::intern(TyKind::Dict(json)),
        ])));
        let class = Ty::new_class("C");
        let object = Ty::object(vec![("b".into(), json), ("a".into(), class)]);
        let plain = Ty::func_rest(
            vec![Ty::union(vec![Ty::F64, Ty::Null]), Ty::array(Ty::Bool)],
            Ty::Void,
            true,
        );
        let (table, at) = TypeTable::new([plain, json, object, plain]);
        assert_eq!(at[0], at[3]);
        let known = |name: &str| (name == "C").then_some(class);
        let back = table.types(at, &known).unwrap();
        assert_eq!((back[0], back[3]), (plain, plain));
        assert!(back[1].is_recursive());
        assert_eq!(back[1].to_string(), "Json");
        let TyKind::Union(members) = back[1].kind() else {
            panic!("{:?}", back[1].kind());
        };
        assert!(members.contains(&Ty::array(back[1])), "{members:?}");
        assert_eq!(
            back[2],
            Ty::object(vec![("b".into(), back[1]), ("a".into(), class)])
        );
        assert!(table.types([99], &known).is_none());
    }

    #[test]
    fn shortens_shared_and_deep_types() {
        let mut t = Ty::F64;
        for _ in 0..8 {
            t = Ty::object(["a", "b", "c", "d"].map(|n| (n.into(), t)).into());
        }
        let text = Ty::func(vec![t], t).to_string();
        assert!(text.starts_with("({ a: { a: "));
        assert!(text.ends_with("..."));
        assert!(text.len() <= Ty::MAX_NAME_BYTES);

        let deep = (0..100).fold(Ty::Str, |t, _| Ty::array(t));
        assert_eq!(
            deep.name(),
            format!("...{}", "[]".repeat(Ty::MAX_NAME_DEPTH))
        );
    }

    #[test]
    fn bounds_nested_instance_names() {
        let mut arg = Ty::F64;
        for _ in 0..10 {
            let name = Ty::instance_name("Box", &[arg; 4]);
            assert!(name.len() <= Ty::MAX_NAME_BYTES);
            arg = Ty::new_interface(&name);
        }
    }

    #[test]
    fn limits_names_at_character_boundaries() {
        let exact = "x".repeat(Ty::MAX_NAME_BYTES);
        assert_eq!(Ty::new_class(&exact).name(), exact);
        let long = "界".repeat(Ty::MAX_NAME_BYTES);
        for ty in [
            Ty::new_interface(&long),
            Ty::object(vec![(long.clone(), Ty::F64)]),
            Ty::lit(Lit::Str(long)),
        ] {
            let text = ty.to_string();
            assert!(text.len() <= Ty::MAX_NAME_BYTES);
            assert!(text.ends_with("..."));
        }
    }

    #[test]
    fn interning_gives_identical_handles() {
        let a = Ty::array(Ty::I32);
        let b = Ty::array(Ty::I32);
        assert_eq!(a, b);
        assert_ne!(a, Ty::array(Ty::F64));
        assert_eq!(a.elem(), Some(Ty::I32));
        assert_eq!(Ty::array(a).to_string(), "i32[][]");
        assert_eq!(*Ty::Str.kind(), TyKind::Str);
        assert!(a.is_reference() && Ty::Str.is_reference() && !Ty::F64.is_reference());
        let c1 = Ty::new_class("Point");
        let c2 = Ty::new_class("Point");
        assert_ne!(c1, c2, "each declaration is a distinct class");
        assert_eq!(c1.to_string(), "Point");
        assert!(c1.is_reference());
        let o1 = Ty::object(vec![("y".into(), Ty::Str), ("x".into(), Ty::F64)]);
        let o2 = Ty::object(vec![("x".into(), Ty::F64), ("y".into(), Ty::Str)]);
        assert_eq!(o1, o2, "object types are structural");
        assert_eq!(o1.to_string(), "{ x: number; y: string }");
        assert!(o1.is_structural() && Ty::new_interface("I").is_structural());
        let u = Ty::union([Ty::Str, Ty::Null, Ty::union([Ty::F64, Ty::Str])]);
        assert_eq!(u, Ty::union([Ty::Null, Ty::F64, Ty::Str]));
        assert_eq!(u.to_string(), "number | string | null");
        assert_eq!(
            Ty::union([Ty::Null, Ty::new_class("N")]).to_string(),
            "N | null"
        );
        assert!(u.is_nullable() && u.is_reference());
        assert_eq!(u.non_null(), Ty::union([Ty::F64, Ty::Str]));
        assert_eq!(Ty::union([Ty::Str, Ty::Null]).non_null(), Ty::Str);
        assert_eq!(u.without(Ty::union([Ty::Null, Ty::Str])), Ty::F64);
        assert_eq!(Ty::union([Ty::Str]), Ty::Str);
    }
}
