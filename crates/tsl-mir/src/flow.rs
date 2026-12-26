//! What reaches where: by variable, the classes of the objects, the
//! functions of the closures and the types of the arrays that it can hold,
//! over the whole program. A member of an interface read from a variable
//! that only ever holds objects of one class (or of classes that agree on
//! it) is a field; a function value that is always the same function is
//! called directly ([`resolve_flows`]).
//!
//! The analysis follows values by what made them ([`Origin`]), not by the
//! object: all objects of a class share one place per field, all closures
//! of a function one per captured value, all arrays of a type one for their
//! elements. Those places, parameters, results and globals are [`Cell`]s;
//! a value stored in one is in every variable read from it.
//!
//! Values the program's typed code cannot follow (`any` operations,
//! dictionaries, the host, the runtime library) go to and come from the
//! *unknown* ([`Origin::Any`]). What is given to it is *lost*: anything may
//! be read from it and called on it. So what a lost object, array or closure
//! holds is lost, the parameters of the lost functions and of lost objects'
//! methods may be unknown too, and what they return is lost. An unknown value
//! is one of the lost ones or made by the runtime. (A variable that may hold
//! unknown values may hold others too, which are not lost by that.)
//!
//! The fields of a lost object are still known: only the program writes
//! them, by a field access (of an unknown object: [`Flow::strays`]), through
//! an interface, or by name (`o[k] = v` on `any`), which makes those of the
//! classes it can reach unknown ([`Flow::rewrite`]). The host has no way to
//! write them, and `Object.defineProperty` cannot replace them, it only adds
//! properties ([`Flow::extended`]).
//!
//! Accesses of unknown objects count by the type the program gives them at
//! the site (the `class` of a field access, the `ty` of an array write): only
//! the lost objects that may have it are written, or read ([`Cell::Lost`]).
//!
//! Only what can run counts: a function from when something calls it, a
//! block from when a branch goes to it ([`Flow::live`]). `null` and
//! `undefined` are in no set, so a variable nothing gets to holds one of
//! them: what follows the check that it does not is cut, and so is what
//! runs only when it passes a type test ([`Flow::ends`], [`impossible`]).

mod members;
mod narrow;
mod places;
mod report;
mod resolve;
mod sets;
mod solve;
mod types;

use std::{collections::VecDeque, rc::Rc};

use tsl_diagnostics::map::{HashMap, HashSet};

use self::{
    members::{member_names, Families},
    narrow::{tests, Narrow},
    resolve::{same_code, New},
    sets::{Set, Sets},
    solve::{boxes, gets, reads_ahead},
    types::{arrays_of, tuple_classes, Types},
};
use crate::{ClassKind, ElemKind, FuncId, Program, Terminator, TypeDesc, TypeTest};

/// What made a value. (`undefined` and `null` are in no set: any variable
/// may hold them.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Origin {
    /// Unknown: anything lost, or made by the runtime.
    Any(Source),
    /// A string.
    Str,
    /// A boxed `number`.
    Num,
    /// A boxed number of another kind (`i32`).
    Int,
    /// A boxed boolean.
    Bool,
    /// An object of exactly this class.
    Class(u32),
    /// A closure of this function.
    Func(u32),
    /// An array of this type (`Program::array_types`).
    Array(u32),
    /// A box of a captured variable (by the instruction making it).
    Box(u32),
}

/// Where unknown values come from (all are treated alike: this is for
/// `TSL_DYNAMIC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Source {
    /// Results of host functions.
    Host,
    /// Arguments of functions that the host or code using `any` may call.
    Caller,
    /// Values of dictionaries.
    Dict,
    /// Results of calls and accesses of `any` values.
    Dynamic,
    /// Properties of objects written by a computed name.
    Named,
    /// Elements of arrays and variables in the hands of unknown code.
    Shared,
    /// What casts of `any` make or check.
    Cast,
    /// Caught exceptions.
    Caught,
    /// What the runtime library makes, and the fields of such objects.
    Runtime,
    /// Members of values that cannot have them, or have them in another
    /// form.
    Other,
    /// More than [`Sets::MAX`] origins.
    Many,
}

impl Source {
    const ALL: [(Source, &'static str); 11] = [
        (Source::Host, "results of host functions"),
        (
            Source::Caller,
            "arguments given by the host or through `any`",
        ),
        (Source::Dict, "values of dictionaries"),
        (Source::Dynamic, "results of operations on `any`"),
        (Source::Named, "properties written by a computed name"),
        (Source::Shared, "elements of arrays the host or `any` has"),
        (Source::Cast, "results of casts of `any`"),
        (Source::Caught, "caught exceptions"),
        (Source::Runtime, "objects the runtime makes"),
        (Source::Other, "values with the member in another form"),
        (Source::Many, "too many origins to follow"),
    ];
}

/// A place values are stored in, other than a variable of one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Cell {
    Param(u32, u32),
    Ret(u32),
    Global(u32),
    /// A field at a byte offset of a class.
    Field(u32, u32),
    /// A property a class does not declare, by [`Flow::name`]: nothing,
    /// unless its objects may have got it.
    Absent(u32, u32),
    Capture(u32, u32),
    Elem(u32),
    Boxed(u32),
    /// A field at a byte offset of any lost object of a class or its
    /// subclasses: what reading it of an unknown object gives.
    Lost(u32, u32),
}

/// The contents of a [`Cell`] and the functions that read it.
#[derive(Default)]
struct Place {
    set: Set,
    readers: Vec<u32>,
}

struct Flow<'p> {
    prog: &'p Program,
    types: Types<'p>,
    /// By function (once needed), what the type tests before each block say.
    narrowed: HashMap<u32, Rc<Vec<Vec<Narrow>>>>,
    /// The origins of a set that pass (or fail) a test.
    passing: HashMap<(Set, TypeTest, bool), Set>,
    /// Where each class implements each interface (`Program::itables`).
    itables: HashMap<(u32, u32), usize>,
    /// By class, its itables.
    of_class: Vec<Vec<usize>>,
    sets: Sets,
    /// By function, what its variables hold.
    vars: Vec<Vec<Set>>,
    cells: HashMap<Cell, u32>,
    places: Vec<Place>,
    /// By class, the cells of its fields and absent properties (made so
    /// far).
    fields: Vec<Vec<(Cell, u32)>>,
    /// By function, the first one with the same code ([`same_code`]).
    same_code: Vec<u32>,
    /// By function, the field it gives ([`gets`]).
    gets: Vec<Option<(u32, ElemKind)>>,
    /// Property names, by index.
    names: HashMap<String, u32>,
    lost: HashSet<Origin>,
    /// The sets whose origins are.
    lost_sets: HashSet<Set>,
    /// By class, the names of its members ([`Self::lacking`]).
    members: Vec<HashSet<&'p str>>,
    /// Classes whose objects the runtime makes too: all their fields are
    /// unknown.
    made: Vec<bool>,
    /// Classes whose objects code may write to by any name.
    rewritten: Vec<bool>,
    /// Classes whose objects may have got properties they do not declare.
    extended: Vec<bool>,
    /// The same of every lost class.
    rewrites_lost: bool,
    extends_lost: bool,
    /// The functions whose closures may have got properties.
    extended_funcs: HashSet<u32>,
    /// The names of properties written to objects of any lost class.
    named: HashSet<u32>,
    /// The fields of the program's classes.
    families: Families,
    /// By field (of `families`), the [`Cell::Lost`] ones.
    lost_reads: HashMap<u32, Vec<u32>>,
    /// By field, what is written to it in unknown objects, by the class of
    /// the site.
    strays: HashMap<u32, Vec<(u32, Set)>>,
    /// The fields among them written in constructors (whose `this` is only
    /// unknown in a class with a great many subclasses).
    ctor_strays: HashSet<u32>,
    /// By the array type of the site, what is written to elements of unknown
    /// arrays.
    elem_strays: HashMap<u32, Set>,
    /// By array type, whether a cast of an unknown value may give it to
    /// arrays of another type.
    cast_arrays: Vec<bool>,
    /// The casts ([`Program::casts`]) that unknown values go through.
    casts_run: HashSet<u32>,
    /// By element type ([`element`]), the array types.
    arrays_of: HashMap<String, Vec<u32>>,
    /// More arrays may be seen as another type than when their elements were
    /// last written.
    reseen: bool,
    /// By array type, whether the host was given such an array: a native
    /// extension may write to it.
    handed: Vec<bool>,
    /// Functions the host was given: it may write to the arrays they return.
    handed_funcs: HashSet<u32>,
    /// What was written through interfaces to unknown objects.
    iface_strays: HashSet<(u32, u32, Set)>,
    /// Functions whose results are lost.
    ret_lost: Vec<bool>,
    /// The first box of each function (`Origin::Box` of its first
    /// instruction making one).
    first_box: Vec<u32>,
    /// Functions where a variable is read before (in the order of the code)
    /// what defines it: going through them once may not be enough.
    repeats: Vec<bool>,
    /// Functions to go through (again).
    work: VecDeque<u32>,
    queued: Vec<bool>,
    /// By function, the type test of its argument it does, if it does only
    /// that (`Array.isArray`).
    tests: Vec<Option<TypeTest>>,
    /// By function, the blocks that may run (`None`: nothing calls it).
    live: Vec<Option<Vec<bool>>>,
    /// Sets to lose.
    losing: Vec<Set>,
}

impl<'p> Flow<'p> {
    fn new(prog: &'p Program, roots: &[FuncId]) -> Self {
        let mut of_class = vec![Vec::new(); prog.classes.len()];
        for (i, t) in prog.itables.iter().enumerate() {
            if let Some(list) = of_class.get_mut(t.class as usize) {
                list.push(i);
            }
        }
        let mut boxed = 0;
        let first_box = (prog.funcs.iter())
            .map(|f| {
                let first = boxed;
                boxed += f.blocks.iter().map(|b| boxes(&b.insts)).sum::<u32>();
                first
            })
            .collect();
        let n = prog.funcs.len();
        let mut flow = Self {
            prog,
            types: Types::new(prog),
            narrowed: HashMap::default(),
            passing: HashMap::default(),
            itables: (prog.itables.iter().enumerate())
                .map(|(i, t)| ((t.class, t.iface), i))
                .collect(),
            of_class,
            sets: Sets::new(),
            vars: (prog.funcs.iter())
                .map(|f| vec![Sets::EMPTY; f.vars.len()])
                .collect(),
            cells: HashMap::default(),
            places: Vec::new(),
            fields: vec![Vec::new(); prog.classes.len()],
            same_code: (0..prog.funcs.len() as u32).collect(),
            gets: gets(prog),
            tests: tests(prog),
            names: HashMap::default(),
            lost: HashSet::default(),
            lost_sets: HashSet::default(),
            members: prog.classes.iter().map(member_names).collect(),
            made: vec![false; prog.classes.len()],
            rewritten: vec![false; prog.classes.len()],
            extended: vec![false; prog.classes.len()],
            rewrites_lost: false,
            extends_lost: false,
            extended_funcs: HashSet::default(),
            named: HashSet::default(),
            families: Families::new(prog),
            lost_reads: HashMap::default(),
            strays: HashMap::default(),
            ctor_strays: HashSet::default(),
            elem_strays: HashMap::default(),
            cast_arrays: vec![false; prog.array_types.len()],
            casts_run: HashSet::default(),
            arrays_of: arrays_of(prog),
            reseen: false,
            handed: vec![false; prog.array_types.len()],
            handed_funcs: HashSet::default(),
            iface_strays: HashSet::default(),
            ret_lost: vec![false; n],
            first_box,
            repeats: prog.funcs.iter().map(reads_ahead).collect(),
            work: VecDeque::new(),
            queued: vec![false; n],
            live: vec![None; n],
            losing: Vec::new(),
        };
        flow.start(roots);
        flow
    }

    /// What the runtime and the host hold and call by themselves.
    fn start(&mut self, roots: &[FuncId]) {
        let prog = self.prog;
        for &f in roots.iter().chain([&prog.init]) {
            self.open_function(f.0, None);
            let s = self.sets.one(Origin::Func(f.0));
            self.hand(s);
        }
        for i in &prog.ifaces {
            let adapters = (i.fields.iter().map(|f| f.adapter))
                .chain(i.methods.iter().map(|m| m.adapter))
                .flatten();
            for f in adapters {
                self.open_function(f, None);
            }
        }
        // (The methods of strings and arrays.)
        for t in &prog.itables {
            if t.class as usize >= prog.classes.len() {
                for f in &t.methods {
                    self.open_function(f.0, None);
                }
            }
        }
        let mut made: Vec<u32> = Vec::new();
        for (c, layout) in prog.classes.iter().enumerate() {
            let plain = matches!(
                layout.kind,
                ClassKind::Plain | ClassKind::ObjectLiteral | ClassKind::Map | ClassKind::Set
            );
            if !plain {
                made.push(c as u32);
            }
        }
        if let Some(e) = &prog.errors {
            made.extend([e.error, e.type_error, e.range_error, e.syntax_error]);
        }
        for t in &prog.types {
            if let TypeDesc::Object { class, .. } = t {
                made.push(*class);
            }
        }
        for t in &prog.casts {
            tuple_classes(t, &mut made);
        }
        for c in made {
            let s = self.sets.one(Origin::Class(c));
            self.lose(s);
            self.made[c as usize] = true;
        }
        self.settle_lost();
    }
}

/// Decides at compile time what the whole program's flow of values settles:
/// accesses of interface members and `any` properties become field accesses,
/// calls of methods and function values direct calls, and type tests and
/// casts constants and copies, where every value that can be there (see the
/// module) gives the same. `roots` are the functions the host calls. Returns
/// how many instructions changed.
pub fn resolve_flows(prog: &mut Program, roots: &[FuncId]) -> usize {
    let mut flow = Flow::new(prog, roots);
    flow.run();
    flow.same_code = same_code(prog, &mut flow);
    let mut changes: Vec<(u32, u32, u32, New)> = Vec::new();
    // Where blocks end.
    let mut cuts: HashMap<(u32, u32), u32> = HashMap::default();
    for f in 0..prog.funcs.len() as u32 {
        let resolved = flow.resolve(f);
        changes.extend(
            resolved
                .changes
                .into_iter()
                .map(|(b, k, inst)| (f, b, k, inst)),
        );
        cuts.extend(resolved.cuts.into_iter().map(|(b, k)| ((f, b), k)));
    }
    if tsl_diagnostics::timing::enabled() {
        eprintln!(
            "timing flows: {} sets, {} places, {} lost, {} instructions resolved",
            flow.sets.sets.len(),
            flow.places.len(),
            flow.lost.len(),
            changes.len()
        );
    }
    if std::env::var_os("TSL_DYNAMIC").is_some() {
        report::explain(prog, &flow, &changes, &cuts);
    }
    let n = changes.len();
    for ((f, b), k) in cuts {
        let block = &mut prog.funcs[f as usize].blocks[b as usize];
        block.insts.truncate(k as usize);
        block.locs.truncate(k as usize);
        block.term = Terminator::Unreachable;
    }
    // (From the last, as some become several.)
    for (f, b, k, new) in changes.into_iter().rev() {
        let f = &mut prog.funcs[f as usize];
        let insts = new.put(f);
        let block = &mut f.blocks[b as usize];
        let k = k as usize;
        if let Some(&loc) = block.locs.get(k) {
            block.locs.splice(k..=k, insts.iter().map(|_| loc));
        }
        block.insts.splice(k..=k, insts);
    }
    n
}
