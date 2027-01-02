//! Functions, classes, interfaces and the program they make.

use super::{
    inst::{Inst, Terminator},
    loc::{InlineLoc, Position, SourceLoc},
    types::{
        BlockId, CastTarget, DynParam, DynRet, DynSig, ElemKind, FuncId, MTy, StrId, TypeDesc, Var,
    },
};
use crate::{
    diagnostics::names::CALL_MEMBER,
    hir::{ClassKind, TypeOfTag},
};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Block {
    pub insts: Vec<Inst>,
    /// Source locations parallel to `insts` (may be empty if omitted).
    #[serde(default)]
    pub locs: Vec<SourceLoc>,
    pub term: Terminator,
    /// Source location of `term`.
    #[serde(default)]
    pub term_loc: SourceLoc,
    /// Where an exception raised in this block goes: the handler block
    /// and the variable that receives the error object.
    pub handler: Option<(BlockId, Var)>,
}

impl Block {
    /// A block without instructions.
    pub fn empty(term: Terminator, term_loc: SourceLoc) -> Self {
        Self {
            insts: Vec::new(),
            locs: Vec::new(),
            term,
            term_loc,
            handler: None,
        }
    }

    /// Whether the instructions have locations (also when there are none
    /// yet).
    fn has_locs(&self) -> bool {
        self.locs.len() == self.insts.len()
    }

    /// Appends `inst`, from `loc`.
    pub fn push(&mut self, inst: Inst, loc: SourceLoc) {
        self.insert(self.insts.len(), inst, loc);
    }

    /// Inserts `inst`, from `loc`, before the instruction at `at`.
    pub fn insert(&mut self, at: usize, inst: Inst, loc: SourceLoc) {
        if self.has_locs() {
            self.locs.insert(at, loc);
        }
        self.insts.insert(at, inst);
    }

    /// Removes the instruction at `at`; returns it and its location.
    pub fn remove(&mut self, at: usize) -> (Inst, SourceLoc) {
        let loc = if self.has_locs() {
            self.locs.remove(at)
        } else {
            SourceLoc::NONE
        };
        (self.insts.remove(at), loc)
    }

    /// Keeps the instructions for which `keep` holds; returns whether any
    /// was removed.
    pub fn retain(&mut self, mut keep: impl FnMut(usize, &Inst) -> bool) -> bool {
        let has_locs = self.has_locs();
        let (mut i, mut kept) = (0, 0);
        self.insts.retain(|inst| {
            let stays = keep(i, inst);
            if stays {
                if has_locs {
                    self.locs[kept] = self.locs[i];
                }
                kept += 1;
            }
            i += 1;
            stays
        });
        if has_locs {
            self.locs.truncate(kept);
        }
        kept < i
    }

    /// Makes the ways out of the block, also to its handler, go to block
    /// `map(b)` instead of `b`.
    pub fn map_targets(&mut self, map: impl Fn(usize) -> usize) {
        let to = |t: &mut BlockId| *t = BlockId(map(t.0 as usize) as u32);
        match &mut self.term {
            Terminator::Jump(t) => to(t),
            Terminator::Branch { then, else_, .. } => {
                to(then);
                to(else_);
            }
            Terminator::Return(_) | Terminator::Throw(_) | Terminator::Unreachable => {}
        }
        if let Some((h, _)) = &mut self.handler {
            to(h);
        }
    }

    pub fn loc_at(&self, i: usize) -> SourceLoc {
        self.locs.get(i).copied().unwrap_or(SourceLoc::NONE)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub name: String,
    /// The first `params.len()` variables are the parameters.
    pub params: Vec<Var>,
    pub ret: Option<MTy>,
    pub vars: Vec<MTy>,
    /// `blocks[0]` is the entry block.
    pub blocks: Vec<Block>,
    /// For closures: whether each captured slot holds a reference.
    pub captures: Option<Vec<bool>>,
    /// The signature for calls through `any`.
    pub dyn_sig: DynSig,
    /// Declaration source location (fallback for frames without per-instruction
    /// loc).
    #[serde(default)]
    pub source: SourceLoc,
    /// Which variables never hold `null` / `undefined` wherever they are
    /// read (every assignment makes a fresh object or a checked value; see
    /// `insert_null_checks`). Shorter than `vars` when the rest are not
    /// known to be.
    #[serde(default)]
    pub non_null: Vec<bool>,
    /// Whether its result says of what type a value is (`x is T`, `asserts x
    /// is T`), whatever it looks at to tell.
    #[serde(default)]
    pub predicate: bool,
}

impl Function {
    /// A new variable of type `ty`.
    pub fn new_var(&mut self, ty: MTy) -> Var {
        self.vars.push(ty);
        Var(self.vars.len() as u32 - 1)
    }

    /// Whether it is an adapter: it stands for the function that is its
    /// first capture, which calls through `any` call.
    pub fn stands_for_captured(&self) -> bool {
        self.captures.as_ref().is_some_and(|c| !c.is_empty())
            && self.dyn_sig.closure.identity == crate::hir::FnIdentity::Captured
    }

    /// Whether its first parameter is read.
    pub fn uses_first_param(&self) -> bool {
        let Some(&first) = self.params.first() else {
            return false;
        };
        let mut used = false;
        for b in &self.blocks {
            b.insts.iter().for_each(|i| i.uses(|v| used |= v == first));
            b.term.uses(|v| used |= v == first);
        }
        used
    }

    /// Whether variable `v` is known never to hold `null` / `undefined`.
    pub fn is_non_null(&self, v: Var) -> bool {
        self.non_null.get(v.0 as usize).copied().unwrap_or(false)
    }

    /// Records that variable `v` never holds `null` / `undefined`.
    pub fn set_non_null(&mut self, v: Var) {
        let i = v.0 as usize;
        if self.non_null.len() <= i {
            self.non_null.resize(i + 1, false);
        }
        self.non_null[i] = true;
    }
}

/// An array type of the program.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ArrayType {
    /// The type, for messages (`number[]`).
    pub name: String,
    pub elem: ElemKind,
    /// The check ([`Program::casts`]) of values written to arrays of this
    /// type through sites of another type ([`Inst::ArrayStoreCheck`]);
    /// `None` when there is nothing to check.
    #[serde(default)]
    pub check: Option<u32>,
    /// For a tuple type stored as an array: the checks of its elements by
    /// index (`check` beyond them).
    #[serde(default)]
    pub index_checks: Vec<Option<u32>>,
    /// Whether its elements may also be numbers or booleans stored as they are
    /// (see `crate::hir::ViewFns`).
    pub either: bool,
    /// As [`ClassLayout::key`].
    pub key: u64,
}

/// The array type of arrays used as several types none of which has all that
/// the others have (`any` cast to each): a write must fit all of them. Which
/// they are is kept by the heap (`crate::runtime::Heap::array_types_of`).
pub const MIXED_ARRAYS: u32 = 0;

/// What the runtime checks of the values written to arrays of a type.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ArrayChecks {
    /// See [`ArrayType::check`].
    pub elem: Option<u32>,
    /// See [`ArrayType::index_checks`].
    pub by_index: Vec<Option<u32>>,
    /// See [`ArrayType::either`].
    pub either: bool,
    /// The kind of the elements, of an array of numbers or booleans.
    pub prim: Option<super::PrimKind>,
}

/// Rows of the itable index after those of the classes, before one row per
/// array type ([`Program::array_types`]): strings, and arrays without a type
/// (made by the runtime or the host, see [`Inst::ArrayTag`]) by element
/// representation ([`array_row`]).
pub const BUILTIN_ROWS: u32 = 8;

/// The row of strings among [`BUILTIN_ROWS`].
pub const STR_ROW: u32 = 0;

/// The row among [`BUILTIN_ROWS`] of arrays whose elements have
/// representation tag `prim` ([`ElemKind::prim_tag`]).
pub fn array_row(prim: u8) -> u32 {
    1 + if prim == 255 { 6 } else { prim.min(5) as u32 }
}

/// How objects of `class` implement interface `iface`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ITable {
    /// A class, or `classes.len() + row` for a built-in type: one of the
    /// [`BUILTIN_ROWS`], or `BUILTIN_ROWS + i` for array type `i`.
    pub class: u32,
    pub iface: u32,
    /// Offset and representation of each interface field in the class
    /// ([`ABSENT_FIELD`]: none, the property read and written by name).
    pub fields: Vec<(u32, ElemKind)>,
    pub methods: Vec<FuncId>,
}

/// In [`ITable::fields`]: an optional property the class does not have.
pub const ABSENT_FIELD: u32 = u32::MAX;

/// See [`Inst::FieldGet`].
pub const NO_CLASS: u32 = u32::MAX;

/// An interface as values without an itable for it are used through it
/// (an open interface, see `hir::Iface::open`): its members by name.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct IfaceMeta {
    pub fields: Vec<IfaceFieldMeta>,
    pub methods: Vec<IfaceMethodMeta>,
    pub open: bool,
}

/// A field of an [`IfaceMeta`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IfaceFieldMeta {
    pub name: String,
    /// How a property read by name becomes the field's type.
    pub cast: DynParam,
    /// How a value of the field's type becomes `any` (to be written).
    pub boxed: DynRet,
    /// For a function-typed field: the classes whose objects hold its
    /// values (see `hir::Iface::field_classes`).
    pub classes: Option<Vec<u32>>,
    /// The function making a value from an object of another class one of
    /// the field's type (see `hir::Iface::field_adapters`).
    pub adapter: Option<u32>,
}

/// A method of an [`IfaceMeta`]; `get#x` / `set#x` read and write
/// property `x`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IfaceMethodMeta {
    pub name: String,
    /// For a getter of a function type: the classes whose objects hold
    /// its values (see `hir::Iface::getter_classes`).
    pub classes: Option<Vec<u32>>,
    /// The same as [`IfaceFieldMeta::adapter`], for a getter.
    pub adapter: Option<u32>,
    /// How each argument (without `this`) becomes `any`.
    pub params: Vec<DynRet>,
    /// The last argument is the array of a rest parameter's arguments.
    pub rest: bool,
    /// How the result becomes the return type (`None`: `void`).
    pub ret: Option<DynParam>,
}

/// The memory layout and dispatch table of a class.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClassLayout {
    pub name: String,
    pub kind: ClassKind,
    pub parent: Option<u32>,
    /// Object size in bytes, header included.
    pub size: u32,
    /// Byte offset and representation of each field (in `hir::Class`
    /// order).
    pub fields: Vec<(u32, ElemKind)>,
    /// Offsets of reference fields (for the collector).
    pub ptr_offsets: Vec<u32>,
    /// Field names (in `fields` order), for dynamic access.
    pub field_names: Vec<String>,
    /// By field, whether it is one of the standard library's own
    /// (`hir::Field::internal`); empty when none is.
    pub internal: Vec<bool>,
    /// See `hir::Class::error`.
    pub error: Option<String>,
    /// How `any` values are stored in each field.
    pub field_casts: Vec<DynParam>,
    /// The offsets of the fields of string literal types that take no other
    /// strings either (see `hir::Field::tag`).
    pub tags: Vec<u32>,
    /// By field, whether code assigns it other than in making the object
    /// (its literal, `this` in its constructor).
    pub assigned: Vec<bool>,
    /// Method names and their vtable slots, for dynamic calls.
    pub methods: Vec<(String, u32)>,
    pub vtable: Vec<FuncId>,
    /// See `hir::Class::own_methods`.
    pub own_methods: Vec<String>,
    /// See `hir::Class::shown`.
    pub shown: Option<String>,
    /// What it is, in a program that others can go on from (`hir::Class::
    /// key`); else 0.
    pub key: u64,
}

impl ClassLayout {
    /// What `typeof` gives for its objects.
    pub fn type_of(&self) -> TypeOfTag {
        match self.kind {
            ClassKind::ClassValue | ClassKind::Function => TypeOfTag::Function,
            ClassKind::BigInt => TypeOfTag::BigInt,
            ClassKind::Symbol => TypeOfTag::Symbol,
            // A function with properties: its function is `#call`.
            _ if self.field_names.iter().any(|n| n == CALL_MEMBER) => TypeOfTag::Function,
            _ => TypeOfTag::Object,
        }
    }

    /// The non-zero 8-byte words (byte offset, value) of a new object:
    /// its fields start as `undefined`, which is not 0 in a `number` or
    /// `boolean` field (`crate::runtime::UNDEFINED_F64`, `UNDEFINED_BOOL`).
    pub fn initial_words(&self) -> Vec<(u32, u64)> {
        let mut words: Vec<(u32, u64)> = Vec::new();
        for &(off, elem) in &self.fields {
            let (at, bits) = match elem {
                ElemKind::F64 => (off, UNDEFINED_F64_BITS),
                ElemKind::Bool => (off & !7, 2u64 << ((off & 7) * 8)),
                _ => continue,
            };
            match words.iter_mut().find(|(o, _)| *o == at) {
                Some((_, w)) => *w |= bits,
                None => words.push((at, bits)),
            }
        }
        words.sort_unstable();
        words
    }
}

/// By class, the classes whose objects are instances of it, in order: it,
/// its subclasses, and for a generic class (`C`, as `instanceof C` names it)
/// its instances (`C<number>`) and theirs.
pub fn instances(classes: &[ClassLayout]) -> Vec<Vec<u32>> {
    let generic: std::collections::HashMap<&str, u32> = classes
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.name.contains('<'))
        .map(|(i, c)| (c.name.as_str(), i as u32))
        .collect();
    let mut out = vec![Vec::new(); classes.len()];
    for k in 0..classes.len() as u32 {
        let mut next = Some(k);
        while let Some(c) = next {
            let class = &classes[c as usize];
            let base = class.name.split_once('<').map(|(base, _)| base);
            for of in [Some(c), base.and_then(|b| generic.get(b).copied())] {
                let list: Option<&mut Vec<u32>> = of.map(|of| &mut out[of as usize]);
                if let Some(list) = list.filter(|l| l.last() != Some(&k)) {
                    list.push(k);
                }
            }
            next = class.parent;
        }
    }
    out
}

/// `undefined` in a `number` slot (`crate::runtime::UNDEFINED_F64`).
pub const UNDEFINED_F64_BITS: u64 = 0x7FF0_0000_0000_0001;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HostSig {
    pub name: String,
    pub params: Vec<MTy>,
    pub ret: Option<MTy>,
}

/// The built-in error classes and the byte offsets of their fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ErrorInfo {
    pub error: u32,
    pub type_error: u32,
    pub range_error: u32,
    /// For errors named `SyntaxError` (`JSON.parse`).
    pub syntax_error: u32,
    pub name_offset: u32,
    pub message_offset: u32,
    pub stack_offset: u32,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Program {
    pub funcs: Vec<Function>,
    pub errors: Option<ErrorInfo>,
    pub classes: Vec<ClassLayout>,
    pub n_ifaces: u32,
    pub itables: Vec<ITable>,
    /// By interface (see [`IfaceMeta`]).
    #[serde(default)]
    pub ifaces: Vec<IfaceMeta>,
    /// The array types of the program (each array knows its type, see
    /// [`Inst::ArrayNew`]).
    #[serde(default)]
    pub array_types: Vec<ArrayType>,
    pub globals: Vec<MTy>,
    /// By global, whether it is declared with `const` (for
    /// [`crate::mir::fold_constant_globals`]).
    #[serde(skip)]
    pub constants: Vec<bool>,
    /// As [`ClassLayout::key`], by global (empty: they have none).
    pub global_keys: Vec<u64>,
    pub strings: Vec<String>,
    pub init: FuncId,
    pub hosts: Vec<HostSig>,
    /// Targets of `CheckedCast`.
    pub casts: Vec<CastTarget>,
    /// Static types described for the runtime library (see
    /// [`TypeDesc`]).
    pub types: Vec<TypeDesc>,
    /// Number of inline cache sites (`DynGet`).
    pub n_ics: u32,
    /// Key lists of dictionary literals (`DictNew`).
    pub key_lists: Vec<Vec<StrId>>,
    /// The own properties of object literals that do not have all fields of
    /// their class in its order: field numbers, with
    /// [`crate::hir::OWN_IF_DEFINED`] (see `crate::runtime::OwnLists`).
    #[serde(default)]
    pub own_lists: Vec<Vec<u32>>,
    /// Source file names indexed by [`Position::file`].
    #[serde(default)]
    pub source_files: Vec<String>,
    /// The places of the instructions ([`SourceLoc::at`]).
    #[serde(default)]
    pub positions: Vec<Position>,
    /// The origins of inlined locations ([`SourceLoc::inlined`]).
    #[serde(default)]
    pub inline_locs: Vec<InlineLoc>,
}
