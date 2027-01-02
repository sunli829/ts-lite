//! A program as native code generation reads it: its functions encoded until
//! they are compiled (most of a large program never are), and what it needs
//! to know of the rest.

use serde::{Deserialize, Serialize};

use crate::mir::{
    table::{Lists, Table, Words},
    CastTarget, Function, PrimKind, Program, StrId,
};

/// An interface method with more implementing classes than this is called
/// through the tables only ([`Packed::iface_targets`]).
const MAX_TARGETS: usize = 4;

/// By interface, where the slot of its itable is after the first slot of a
/// class (or built-in type), and how many methods its itables list (their
/// fields come after them): see [`crate::bytecode::Dispatch`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ifaces(Words);

impl Ifaces {
    pub fn new(ifaces: impl Iterator<Item = [u32; 2]>) -> Self {
        Self(Words::new(ifaces.flatten().collect()))
    }

    /// The slot and the number of methods of `iface`.
    #[inline]
    pub fn get(&self, iface: u32) -> [u32; 2] {
        self.0.as_chunks::<2>().0[iface as usize]
    }
}

/// What a checked cast is to, for native code.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum NativeCast {
    Prim(PrimKind),
    Str,
    /// Left to the runtime.
    Other,
}

/// What native code is generated from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Packed {
    pub funcs: Table<Function>,
    /// By function, a bit each: see [`Packed::captures_refs`].
    captures_refs: Words,
    /// By class: twice the size of its objects, and 1 when they have
    /// references.
    classes: Words,
    /// By class: three words for each of [`Packed::class_init`].
    class_init: Lists,
    /// By class: the classes whose objects are instances of it.
    pub instances: Lists,
    /// By string literal: its length and 1, or 0 when it is not ASCII.
    literals: Words,
    /// How many functions closures are made of, and array types there are:
    /// each has a type id, after those of the classes in this order.
    pub n_closures: u32,
    pub n_array_types: u32,
    /// See [`Program::casts`]: what native code tests itself.
    pub casts: Vec<NativeCast>,
    /// The stride of the table of the classes' methods (see
    /// [`crate::mir::table_stride`]).
    pub vt_stride: u32,
    pub n_ifaces: u32,
    /// See [`crate::bytecode::Dispatch::ifaces`].
    pub ifaces: Ifaces,
    /// By interface, the first of its methods in `iface_targets`.
    iface_first: Words,
    iface_targets: Lists,
}

impl Packed {
    /// `ifaces`: those of the program's bytecode.
    pub fn new(prog: &Program, ifaces: Ifaces) -> Self {
        let mut captures_refs = vec![0; prog.funcs.len().div_ceil(32)];
        for (i, f) in prog.funcs.iter().enumerate() {
            if f.captures.as_ref().is_some_and(|c| c.contains(&true)) {
                captures_refs[i / 32] |= 1 << (i % 32);
            }
        }
        let init = prog.classes.iter().map(|c| {
            let words = c.initial_words().into_iter();
            words.flat_map(|(at, w)| [at, w as u32, (w >> 32) as u32])
        });

        let mut n_methods = 0;
        let iface_first: Vec<u32> = (0..prog.n_ifaces)
            .map(|i| {
                let [_, n] = ifaces.get(i);
                n_methods += n;
                n_methods - n
            })
            .collect();
        let mut iface_targets = vec![Vec::new(); n_methods as usize];
        // (Built-in types have no class id to compare: they take the
        // runtime lookup.)
        let of_classes = |t: &&crate::mir::ITable| (t.class as usize) < prog.classes.len();
        for t in prog.itables.iter().filter(of_classes) {
            for (f, m) in t.methods.iter().zip(iface_first[t.iface as usize]..) {
                iface_targets[m as usize].extend([t.class, f.0]);
            }
        }
        for targets in &mut iface_targets {
            if targets.len() > 2 * MAX_TARGETS {
                targets.clear();
            }
        }

        Self {
            funcs: Table::new(&prog.funcs),
            captures_refs: Words::new(captures_refs),
            classes: Words::new(
                (prog.classes.iter())
                    .map(|c| c.size << 1 | u32::from(!c.ptr_offsets.is_empty()))
                    .collect(),
            ),
            class_init: Lists::new(init.map(Iterator::collect::<Vec<u32>>)),
            instances: Lists::new(crate::mir::instances(&prog.classes)),
            literals: Words::new(
                (prog.strings.iter())
                    .map(|s| if s.is_ascii() { s.len() as u32 + 1 } else { 0 })
                    .collect(),
            ),
            n_closures: prog.funcs.iter().filter(|f| f.captures.is_some()).count() as u32,
            n_array_types: prog.array_types.len() as u32,
            casts: (prog.casts.iter())
                .map(|c| match c {
                    CastTarget::Prim(k) => NativeCast::Prim(*k),
                    CastTarget::Str => NativeCast::Str,
                    _ => NativeCast::Other,
                })
                .collect(),
            vt_stride: crate::mir::table_stride(prog.classes.iter().map(|c| c.vtable.len())),
            n_ifaces: prog.n_ifaces,
            ifaces,
            iface_first: Words::new(iface_first),
            iface_targets: Lists::new(iface_targets),
        }
    }

    pub fn n_classes(&self) -> u32 {
        self.classes.len() as u32
    }

    /// Whether a closure of function `func` captures any reference.
    pub fn captures_refs(&self, func: u32) -> bool {
        self.captures_refs[func as usize / 32] >> (func % 32) & 1 != 0
    }

    /// The size of the objects of `class`, and whether they have references.
    pub fn class(&self, class: u32) -> (u32, bool) {
        let c = self.classes[class as usize];
        (c >> 1, c & 1 != 0)
    }

    /// The length of string literal `s`, when it is ASCII.
    pub fn literal_len(&self, s: StrId) -> Option<u32> {
        self.literals.get(s.0 as usize)?.checked_sub(1)
    }

    /// The non-zero words of a new object of `class`, with their offsets
    /// ([`crate::mir::ClassLayout::initial_words`]).
    pub fn class_init(&self, class: u32) -> impl Iterator<Item = (u32, u64)> + '_ {
        let (words, _) = self.class_init[class as usize].as_chunks::<3>();
        (words.iter()).map(|[at, low, high]| (*at, u64::from(*low) | u64::from(*high) << 32))
    }

    /// Of a method of an interface that few classes implement: the classes
    /// and their functions (none when they are more).
    pub fn iface_targets(&self, iface: u32, method: u32) -> &[[u32; 2]] {
        let at = self.iface_first[iface as usize] + method;
        self.iface_targets[at as usize].as_chunks::<2>().0
    }
}
