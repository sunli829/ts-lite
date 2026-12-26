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

use std::collections::VecDeque;
use std::rc::Rc;

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    BlockId, CastTarget, ClassKind, Const, ConvOp, DynParam, DynRet, ElemKind, FuncId, Function,
    Inst, Intrinsic, MTy, NullKey, NullOp, PrimKind, Program, Terminator, TypeDesc, TypeOfTag,
    TypeTest, Var, ABSENT_FIELD, BUILTIN_ROWS, NO_CLASS, STR_ROW,
};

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

/// A set of origins (an index into [`Sets`]).
type Set = u32;

/// Every set made, each once.
struct Sets {
    sets: Vec<Rc<[Origin]>>,
    index: HashMap<Rc<[Origin]>, Set>,
    joins: HashMap<(Set, Set), Set>,
    /// The sets of one origin.
    ones: HashMap<Origin, Set>,
}

impl Sets {
    const EMPTY: Set = 0;
    /// In place of the sets that got too large: unknown values, and whatever
    /// joins it is lost.
    const FULL: Set = 1;
    /// Larger sets become [`Self::FULL`].
    const MAX: usize = 512;

    fn new() -> Self {
        let none: Rc<[Origin]> = Rc::new([]);
        let full: Rc<[Origin]> = Rc::new([Origin::Any(Source::Many)]);
        Self {
            sets: vec![none.clone(), full.clone()],
            index: [(none, Self::EMPTY), (full, Self::FULL)]
                .into_iter()
                .collect(),
            joins: HashMap::default(),
            ones: HashMap::default(),
        }
    }

    fn get(&self, s: Set) -> Rc<[Origin]> {
        self.sets[s as usize].clone()
    }

    fn make(&mut self, of: Vec<Origin>) -> Set {
        let of: Rc<[Origin]> = of.into();
        if let Some(&s) = self.index.get(&of) {
            return s;
        }
        let s = self.sets.len() as Set;
        self.sets.push(of.clone());
        self.index.insert(of, s);
        s
    }

    fn one(&mut self, o: Origin) -> Set {
        if let Some(&s) = self.ones.get(&o) {
            return s;
        }
        let s = self.make(vec![o]);
        self.ones.insert(o, s);
        s
    }

    fn join(&mut self, a: Set, b: Set) -> Set {
        if a == b || b == Self::EMPTY || a == Self::FULL {
            return a;
        }
        if a == Self::EMPTY || b == Self::FULL {
            return b;
        }
        let key = (a.min(b), a.max(b));
        if let Some(&s) = self.joins.get(&key) {
            return s;
        }
        let (x, y) = (&self.sets[a as usize], &self.sets[b as usize]);
        let mut all: Vec<Origin> = Vec::with_capacity(x.len() + y.len());
        let (mut i, mut j) = (0, 0);
        while let (Some(p), Some(q)) = (x.get(i), y.get(j)) {
            all.push(*p.min(q));
            i += usize::from(p <= q);
            j += usize::from(q <= p);
        }
        all.extend(&x[i..]);
        all.extend(&y[j..]);
        let s = if all.len() == x.len() {
            a
        } else if all.len() == y.len() {
            b
        } else if all.len() > Self::MAX {
            Self::FULL
        } else {
            self.make(all)
        };
        self.joins.insert(key, s);
        s
    }

    /// Unknown values from `source`.
    fn any(&mut self, source: Source) -> Set {
        self.one(Origin::Any(source))
    }

    /// Whether `s` has unknown values.
    fn unknown(&self, s: Set) -> bool {
        // (The first origins.)
        matches!(self.sets[s as usize].first(), Some(Origin::Any(_)))
    }
}

/// The contents of a [`Cell`] and the functions that read it.
#[derive(Default)]
struct Place {
    set: Set,
    readers: Vec<u32>,
}

struct Flow<'p> {
    prog: &'p Program,
    is: Is<'p>,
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
        let mut boxes = 0;
        let first_box = (prog.funcs.iter())
            .map(|f| {
                let first = boxes;
                let insts = f.blocks.iter().flat_map(|b| &b.insts);
                boxes += insts.filter(|i| matches!(i, Inst::BoxNew { .. })).count() as u32;
                first
            })
            .collect();
        let n = prog.funcs.len();
        let mut flow = Self {
            prog,
            is: Is {
                prog,
                instances: crate::instances(&prog.classes),
                itables: (prog.itables.iter().map(|t| (t.class, t.iface))).collect(),
            },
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

    fn cell(&mut self, c: Cell) -> u32 {
        if let Some(&i) = self.cells.get(&c) {
            return i;
        }
        let i = self.places.len() as u32;
        self.cells.insert(c, i);
        // (Places in something lost.)
        let owner = match c {
            Cell::Field(class, _) | Cell::Absent(class, _) => {
                self.fields[class as usize].push((c, i));
                Some(Origin::Class(class))
            }
            Cell::Elem(ty) => Some(Origin::Array(ty)),
            Cell::Boxed(b) => Some(Origin::Box(b)),
            Cell::Param(..)
            | Cell::Ret(_)
            | Cell::Global(_)
            | Cell::Capture(..)
            | Cell::Lost(..) => None,
        };
        let set = match owner {
            Some(_) => self.unseen(c),
            None => Sets::EMPTY,
        };
        self.places.push(Place {
            set,
            readers: Vec::new(),
        });
        i
    }

    /// What `c` holds, for function `f`, which is gone through again when
    /// it changes.
    fn read(&mut self, c: Cell, f: u32) -> Set {
        let i = self.cell(c);
        let p = &mut self.places[i as usize];
        if p.readers.last() != Some(&f) && !p.readers.contains(&f) {
            p.readers.push(f);
        }
        p.set
    }

    /// The index of property name `name`.
    fn name(&mut self, name: &str) -> u32 {
        if let Some(&i) = self.names.get(name) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.insert(name.to_string(), i);
        i
    }

    /// What code that is not followed may have written to `c`, a field or
    /// an absent property.
    fn unseen(&mut self, c: Cell) -> Set {
        let (class, off) = match c {
            Cell::Field(class, off) => (class, off),
            Cell::Absent(class, name) => {
                return if self.may_have(class, Some(name)) {
                    self.sets.any(Source::Named)
                } else {
                    Sets::EMPTY
                };
            }
            Cell::Elem(t) if self.handed[t as usize] => return self.sets.any(Source::Shared),
            Cell::Elem(t) if self.lost.contains(&Origin::Array(t)) => {
                return self.strayed(t);
            }
            Cell::Boxed(b) if self.lost.contains(&Origin::Box(b)) => {
                return self.sets.any(Source::Shared);
            }
            _ => return Sets::EMPTY,
        };
        let k = class as usize;
        let lost = self.lost.contains(&Origin::Class(class));
        if self.made[k] {
            return self.sets.any(Source::Runtime);
        }
        let layout = &self.prog.classes[k];
        let Some(i) = layout.fields.iter().position(|f| f.0 == off) else {
            return self.sets.any(Source::Runtime);
        };
        let named = || {
            let name = self.names.get(&layout.field_names[i]);
            name.is_some_and(|n| self.named.contains(n))
        };
        if self.rewritten[k] || lost && (self.rewrites_lost || named()) {
            let by_name = layout.field_casts.get(i) != Some(&DynParam::Unsupported)
                && !crate::is_method_field(&layout.field_names[i]);
            if by_name {
                if let Some(cast) = layout.field_casts.get(i) {
                    self.run_cast(cast);
                }
                return self.sets.any(Source::Named);
            }
        }
        if lost {
            let field = self.families.get(class, off).expect("a field");
            if layout.assigned[i] || self.ctor_strays.contains(&field) {
                let mut all = Sets::EMPTY;
                for (site, v) in self.strays.get(&field).cloned().unwrap_or_default() {
                    if self.same_field(site, class, off) {
                        all = self.join(all, v);
                    }
                }
                return all;
            }
        }
        Sets::EMPTY
    }

    /// Whether objects of `class` may have got property `name` (`None`: one
    /// not seen yet) though it does not declare it.
    fn may_have(&self, class: u32, name: Option<u32>) -> bool {
        let k = class as usize;
        let lost = || self.lost.contains(&Origin::Class(class));
        self.made[k]
            || self.extended[k]
            || (self.extends_lost || name.is_some_and(|n| self.named.contains(&n))) && lost()
    }

    /// Field `off` of lost class `k` got `s`.
    fn write_lost(&mut self, k: u32, off: u32, s: Set) {
        let Some(field) = self.families.get(k, off) else {
            return;
        };
        for n in 0..self.lost_reads.get(&field).map_or(0, Vec::len) {
            let class = self.lost_reads[&field][n];
            if self.same_field(class, k, off) {
                let i = self.cell(Cell::Lost(class, off));
                self.write_place(i, s);
            }
        }
    }

    /// Writes to the fields of `class` seen so far what is not followed.
    fn write_unseen(&mut self, class: u32) {
        for (c, i) in self.fields[class as usize].clone() {
            self.write_unseen_place(class, c, i);
        }
    }

    /// The same for place `c` (`i`) of an object of `class`.
    fn write_unseen_place(&mut self, class: u32, c: Cell, i: u32) {
        let s = self.unseen(c);
        self.write_place(i, s);
        if self.lost.contains(&Origin::Class(class)) {
            let s = self.places[i as usize].set;
            self.lose(s);
            if let Cell::Field(k, off) = c {
                self.write_lost(k, off, s);
            }
        }
    }

    /// Properties are written by name to the objects of `s`.
    fn rewrite(&mut self, s: Set) {
        if self.sets.unknown(s) && !std::mem::replace(&mut self.rewrites_lost, true) {
            self.extends_lost = true;
            self.write_unseen_of_lost();
        }
        for &o in self.sets.get(s).iter() {
            if let Origin::Func(f) = o {
                self.extended_funcs.insert(f);
            }
            if let Origin::Class(k) = o {
                if !std::mem::replace(&mut self.rewritten[k as usize], true) {
                    self.extended[k as usize] = true;
                    self.write_unseen(k);
                }
            }
        }
    }

    /// Properties are added to the objects of `s`.
    fn extend(&mut self, s: Set) {
        if self.sets.unknown(s) && !std::mem::replace(&mut self.extends_lost, true) {
            self.write_unseen_of_lost();
        }
        for &o in self.sets.get(s).iter() {
            if let Origin::Func(f) = o {
                self.extended_funcs.insert(f);
            }
            if let Origin::Class(k) = o {
                if !std::mem::replace(&mut self.extended[k as usize], true) {
                    self.write_unseen(k);
                }
            }
        }
    }

    fn write_unseen_of_lost(&mut self) {
        for k in 0..self.prog.classes.len() as u32 {
            if self.lost.contains(&Origin::Class(k)) {
                self.write_unseen(k);
            }
        }
    }

    /// Property `name` of an unknown object is written.
    fn write_named(&mut self, name: &str) {
        let name = self.name(name);
        if self.named.insert(name) {
            self.write_unseen_of_lost();
        }
    }

    /// `v` is written to the field that a class has at an offset, of an
    /// unknown object (`ctor`: in a constructor).
    fn stray(&mut self, (class, off): (u32, u32), v: Set, ctor: bool) {
        let Some(field) = self.families.get(class, off) else {
            return;
        };
        let all = ctor && self.ctor_strays.insert(field);
        let of = self.strays.entry(field).or_default();
        let at = of.iter().position(|s| s.0 == class).unwrap_or(of.len());
        if at == of.len() {
            of.push((class, Sets::EMPTY));
        }
        let old = of[at].1;
        let new = self.join(old, v);
        if new != old || all {
            self.strays.get_mut(&field).expect("made above")[at].1 = new;
            for n in 0..self.families.members[field as usize].len() {
                let k = self.families.members[field as usize][n];
                let c = Cell::Field(k, off);
                if self.lost.contains(&Origin::Class(k)) {
                    if let Some(&i) = self.cells.get(&c) {
                        self.write_unseen_place(k, c, i);
                    }
                }
            }
        }
    }

    /// `v` is written to field `member` of interface `iface` of an unknown
    /// object.
    fn iface_stray(&mut self, iface: u32, member: u32, v: Set) {
        if !self.iface_strays.insert((iface, member, v)) {
            return;
        }
        let prog = self.prog;
        // (Objects without the field, or the itable: by its name.)
        if let Some(f) = prog.ifaces[iface as usize].fields.get(member as usize) {
            self.write_named(&f.name);
        }
        for t in prog.itables.iter().filter(|t| t.iface == iface) {
            if (t.class as usize) < prog.classes.len() {
                match t.fields.get(member as usize) {
                    Some(&(off, _)) if off != ABSENT_FIELD => {
                        self.write(Cell::Field(t.class, off), v);
                    }
                    _ => {}
                }
            }
        }
    }

    fn write(&mut self, c: Cell, s: Set) {
        let i = self.cell(c);
        self.write_place(i, s);
        // (Code reads it from what is lost.)
        let owner = match c {
            Cell::Field(k, _) => Origin::Class(k),
            Cell::Elem(t) => Origin::Array(t),
            Cell::Boxed(b) => Origin::Box(b),
            _ => return self.write_result(c, s),
        };
        if self.lost.contains(&owner) {
            self.lose(s);
            if let Cell::Field(k, off) = c {
                self.write_lost(k, off, s);
            }
        }
        if let Cell::Elem(t) = c {
            if self.handed[t as usize] {
                self.hand(s);
            }
        }
    }

    /// `c` got `s`: lost when it is the result of a lost function.
    fn write_result(&mut self, c: Cell, s: Set) {
        if let Cell::Ret(f) = c {
            if self.ret_lost[f as usize] {
                self.lose(s);
            }
            if self.handed_funcs.contains(&f) {
                self.hand(s);
            }
        }
    }

    fn write_place(&mut self, i: u32, s: Set) {
        let old = self.places[i as usize].set;
        let new = self.join(old, s);
        if new == old {
            return;
        }
        let p = &mut self.places[i as usize];
        p.set = new;
        for k in 0..p.readers.len() {
            let f = self.places[i as usize].readers[k];
            if !std::mem::replace(&mut self.queued[f as usize], true) {
                self.work.push_back(f);
            }
        }
    }

    /// The union; what is in one too large is lost.
    fn join(&mut self, a: Set, b: Set) -> Set {
        let s = self.sets.join(a, b);
        if s == Sets::FULL {
            self.lose(a);
            self.lose(b);
        }
        s
    }

    fn lose(&mut self, s: Set) {
        if !matches!(s, Sets::EMPTY | Sets::FULL) && self.lost_sets.insert(s) {
            self.losing.push(s);
        }
    }

    /// Function `f` is called by code that is not followed, with any
    /// arguments (the first: `this`, when given).
    fn open_function(&mut self, f: u32, this: Option<Set>) {
        self.reach(f);
        for i in 0..self.prog.funcs[f as usize].params.len() as u32 {
            let s = match this {
                Some(this) if i == 0 => this,
                _ => self.sets.any(Source::Caller),
            };
            self.write(Cell::Param(f, i), s);
        }
        if !std::mem::replace(&mut self.ret_lost[f as usize], true) {
            // (Called through `any`.)
            for p in &self.prog.funcs[f as usize].dyn_sig.params {
                self.run_cast(p);
            }
            let ret = self.cell(Cell::Ret(f));
            self.lose(self.places[ret as usize].set);
        }
    }

    /// Function `f` is called.
    fn reach(&mut self, f: u32) {
        let live = &mut self.live[f as usize];
        if live.is_none() {
            let mut blocks = vec![false; self.prog.funcs[f as usize].blocks.len()];
            blocks[0] = true;
            *live = Some(blocks);
            if !std::mem::replace(&mut self.queued[f as usize], true) {
                self.work.push_back(f);
            }
        }
    }

    /// What lost array or box holds `c` is lost, and code that is not
    /// followed writes to it.
    fn lose_held(&mut self, c: Cell) {
        let i = self.cell(c);
        self.lose(self.places[i as usize].set);
        let s = self.unseen(c);
        self.write_place(i, s);
        self.lose(s);
    }

    /// The host gets `s`: besides what it can do with lost values, it may
    /// write to arrays (native extensions), those in them and those that
    /// functions it calls return.
    fn hand(&mut self, s: Set) {
        self.lose(s);
        for &o in self.sets.get(s).iter() {
            match o {
                Origin::Array(t) => {
                    if !std::mem::replace(&mut self.handed[t as usize], true) {
                        self.lose_held(Cell::Elem(t));
                        let i = self.cell(Cell::Elem(t));
                        self.hand(self.places[i as usize].set);
                    }
                }
                Origin::Func(f) if self.handed_funcs.insert(f) => {
                    let i = self.cell(Cell::Ret(f));
                    self.hand(self.places[i as usize].set);
                }
                _ => {}
            }
        }
    }

    /// `v` is written to an element of an unknown array, at a site of array
    /// type `site`.
    fn stray_elem(&mut self, site: u32, v: Set) {
        let old = self.elem_strays.get(&site).copied().unwrap_or(Sets::EMPTY);
        let new = self.join(old, v);
        if new != old {
            self.elem_strays.insert(site, new);
            self.write_strayed();
        }
    }

    fn write_strayed(&mut self) {
        for t in 0..self.prog.array_types.len() as u32 {
            if self.lost.contains(&Origin::Array(t)) {
                self.lose_held(Cell::Elem(t));
            }
        }
    }

    /// What [`Self::stray_elem`] may have put in arrays of type `t`.
    fn strayed(&mut self, t: u32) -> Set {
        let mut all = Sets::EMPTY;
        let mut sites: Vec<(u32, Set)> = self.elem_strays.iter().map(|(&s, &v)| (s, v)).collect();
        sites.sort_unstable();
        for (site, v) in sites {
            if site == t || self.seen_as(t, site) {
                let v = self.held(v, self.elem_type(t));
                all = self.join(all, v);
            }
        }
        all
    }

    /// Whether an array of type `t` may be at a site of type `site`:
    /// `Dog[]` is an `Animal[]`, and a cast (of `any`) leaves an array as it
    /// is when its elements pass.
    fn seen_as(&self, t: u32, site: u32) -> bool {
        // (A tuple's elements have types of their own.)
        let tuple = !self.prog.array_types[t as usize].index_checks.is_empty();
        if tuple || self.cast_arrays[site as usize] {
            return true;
        }
        let (Some(site), Some(t)) = (self.elem_type(site), self.elem_type(t)) else {
            return true;
        };
        match (element(site), element(t)) {
            (CastTarget::Class(of), CastTarget::Class(c)) => {
                self.is.passes(Origin::Class(*c), TypeTest::Class(*of)) != Some(false)
            }
            (CastTarget::Class(_), _) => false,
            (CastTarget::Func { .. }, t) => matches!(t, CastTarget::Func { .. }),
            (CastTarget::Str | CastTarget::StrIn(_), t) => {
                matches!(t, CastTarget::Str | CastTarget::StrIn(_))
            }
            (CastTarget::Array(_), t) => matches!(t, CastTarget::Array(_)),
            _ => true,
        }
    }

    /// Unknown values go through the cast that `to` says.
    fn run_cast(&mut self, to: &DynParam) {
        if let DynParam::Cast(c) = to {
            if self.casts_run.insert(*c) {
                let mut elems = Vec::new();
                if let Some(t) = self.prog.casts.get(*c as usize) {
                    array_elements(self.prog, t, &mut elems);
                }
                for e in elems {
                    let arrays = self.arrays_of.get(&format!("{:?}", element(e)));
                    for &t in arrays.into_iter().flatten() {
                        self.reseen |= !std::mem::replace(&mut self.cast_arrays[t as usize], true);
                    }
                }
            }
        }
    }

    /// The type of the elements of arrays of type `t`, when it says what
    /// they are.
    fn elem_type(&self, t: u32) -> Option<&'p CastTarget> {
        let check = self.prog.array_types[t as usize].check?;
        self.prog.casts.get(check as usize)
    }

    /// The origins of `s` that a place of type `ty` may hold: others only
    /// come from values of another type in the same variables.
    fn held(&mut self, s: Set, ty: Option<&CastTarget>) -> Set {
        let Some(ty) = ty else { return s };
        let all = self.sets.get(s);
        let left: Vec<Origin> = (all.iter().copied())
            .filter(|&o| self.is.held(o, ty))
            .collect();
        if s == Sets::FULL || left.len() == all.len() {
            s
        } else {
            self.sets.make(left)
        }
    }

    /// Follows what was lost to all that is reached from it.
    fn settle_lost(&mut self) {
        while !self.losing.is_empty() || self.reseen {
            if std::mem::take(&mut self.reseen) {
                self.write_strayed();
            }
            let Some(s) = self.losing.pop() else { continue };
            for &o in self.sets.get(s).iter() {
                if !self.lost.insert(o) {
                    continue;
                }
                let this = self.sets.one(o);
                match o {
                    Origin::Any(_) | Origin::Str | Origin::Num | Origin::Int | Origin::Bool => {}
                    Origin::Class(c) => {
                        // (Those already read of unknown objects.)
                        for n in 0..self.families.of[c as usize].len() {
                            let (off, field) = self.families.of[c as usize][n];
                            if self.lost_reads.contains_key(&field) {
                                self.cell(Cell::Field(c, off));
                            }
                        }
                        self.write_unseen(c);
                        let prog = self.prog;
                        let tables = self.of_class[c as usize].clone();
                        let methods = (prog.classes[c as usize].vtable.iter())
                            .chain(tables.iter().flat_map(|&t| &prog.itables[t].methods));
                        for f in methods {
                            self.open_function(f.0, Some(this));
                        }
                    }
                    Origin::Func(f) => self.open_function(f, Some(this)),
                    Origin::Array(t) => self.lose_held(Cell::Elem(t)),
                    Origin::Box(b) => self.lose_held(Cell::Boxed(b)),
                }
            }
        }
    }

    fn run(&mut self) {
        while let Some(f) = self.work.pop_front() {
            self.queued[f as usize] = false;
            self.function(f);
        }
    }

    /// Goes through function `f` until nothing changes.
    fn function(&mut self, f: u32) {
        let prog = self.prog;
        let func = &prog.funcs[f as usize];
        let mut vars = std::mem::take(&mut self.vars[f as usize]);
        for (i, p) in func.params.iter().enumerate() {
            if func.vars[p.0 as usize].is_ref() {
                vars[p.0 as usize] = self.read(Cell::Param(f, i as u32), f);
            }
        }
        for b in &func.blocks {
            if let Some((_, caught)) = b.handler {
                let s = self.sets.any(Source::Caught);
                self.define(&mut vars, caught, s);
            }
        }
        let narrowed = match self.narrowed.get(&f) {
            Some(n) => n.clone(),
            None => {
                let n = Rc::new(narrowings(func, &self.tests));
                self.narrowed.insert(f, n.clone());
                n
            }
        };
        // (Not taken: `f` may call itself.)
        let mut live = self.live[f as usize].clone().expect("called");
        loop {
            let mut changed = false;
            let mut back = false;
            let mut next_box = self.first_box[f as usize];
            for (i, (b, says)) in func.blocks.iter().zip(narrowed.iter()).enumerate() {
                if !live[i] {
                    next_box += boxes(&b.insts);
                    continue;
                }
                let mut leads = |to: BlockId| {
                    let to = to.0 as usize;
                    back |= !std::mem::replace(&mut live[to], true) && to <= i;
                };
                if let Some((handler, _)) = b.handler {
                    leads(handler);
                }
                let whole = self.narrow(&mut vars, says);
                if impossible(&vars, says) {
                    next_box += boxes(&b.insts);
                    widen(&mut vars, whole);
                    continue;
                }
                let mut ends = false;
                for (k, inst) in b.insts.iter().enumerate() {
                    if self.ends(func, &vars, inst).is_some() {
                        next_box += boxes(&b.insts[k..]);
                        ends = true;
                        break;
                    }
                    if let Inst::BoxNew { dst, .. } = inst {
                        let s = self.sets.one(Origin::Box(next_box));
                        next_box += 1;
                        changed |= self.define(&mut vars, *dst, s);
                        continue;
                    }
                    let s = self.inst(f, func, &vars, inst);
                    if let Some(d) = inst.def() {
                        if func.vars[d.0 as usize].is_ref() {
                            changed |= self.define(&mut vars, d, s);
                        }
                    }
                }
                match b.term {
                    _ if ends => {}
                    Terminator::Return(Some(v)) if func.vars[v.0 as usize].is_ref() => {
                        self.write(Cell::Ret(f), vars[v.0 as usize]);
                    }
                    Terminator::Throw(v) => self.lose(vars[v.0 as usize]),
                    Terminator::Jump(to) => leads(to),
                    Terminator::Branch { cond, then, else_ } => {
                        let (yes, no) = self.branches(func, &vars, b, cond);
                        if yes {
                            leads(then);
                        }
                        if no {
                            leads(else_);
                        }
                    }
                    _ => {}
                }
                widen(&mut vars, whole);
                if !self.losing.is_empty() || self.reseen {
                    self.settle_lost();
                }
            }
            if !back && (!changed || !self.repeats[f as usize]) {
                break;
            }
        }
        self.live[f as usize] = Some(live);
        self.vars[f as usize] = vars;
    }

    /// Whether what follows `inst` cannot run, as no value but `null` and
    /// `undefined` gets where one is needed (each such use comes after a
    /// check, see [`crate::insert_null_checks`]): from `inst` on
    /// (`Some(true)`), or after it (`Some(false)`: the check, which throws).
    fn ends(&self, f: &Function, vars: &[Set], inst: &Inst) -> Option<bool> {
        let none = |v: Var| f.vars[v.0 as usize].is_ref() && vars[v.0 as usize] == Sets::EMPTY;
        match inst {
            // (Reading or calling them throws too.)
            Inst::CheckNonNull { src: v, .. }
            | Inst::DynGet { object: v, .. }
            | Inst::DynIndex { object: v, .. }
            | Inst::DynCall {
                callee: v,
                name: None,
                ..
            } => none(*v).then_some(false),
            // (No function either.)
            Inst::CallClosure { args, .. } => (self.sets.get(vars[args[0].0 as usize]).iter())
                .all(|o| !matches!(o, Origin::Any(_) | Origin::Func(_)))
                .then_some(true),
            _ => {
                let mut any = false;
                crate::nullcheck::derefs(inst, |v| any |= none(v));
                any.then_some(true)
            }
        }
    }

    /// Whether the branch on `cond` at the end of `b` may be taken, and
    /// whether it may not.
    fn branches(&self, f: &Function, vars: &[Set], b: &crate::Block, cond: Var) -> (bool, bool) {
        let def = b.insts.iter().rev().find(|i| i.def() == Some(cond));
        if let Some(Inst::Const {
            value: Const::Bool(is),
            ..
        }) = def
        {
            return (*is, !*is);
        }
        let Some((src, test)) = def.and_then(|i| type_test(i, &self.tests)) else {
            return (true, true);
        };
        if !f.vars[src.0 as usize].is_ref() {
            return (true, true);
        }
        let null = !f.is_non_null(src);
        let of = self.sets.get(vars[src.0 as usize]);
        match test {
            TypeTest::Nullish => (null, !of.is_empty()),
            TypeTest::Null | TypeTest::Undefined => (null, null || !of.is_empty()),
            _ => {
                let may = |is: bool| of.iter().any(|&o| self.is.passes(o, test) != Some(!is));
                let object = test == TypeTest::TypeOf(TypeOfTag::Object);
                (may(true) || null && object, may(false) || null)
            }
        }
    }

    /// Leaves in `vars` what can be there in a block, where type tests say
    /// `says`; what was there, for [`widen`] after it.
    fn narrow(&mut self, vars: &mut [Set], says: &[Narrow]) -> Vec<(Var, Set)> {
        let mut whole = Vec::new();
        for n in says {
            let s = vars[n.var.0 as usize];
            let left = self.passing(s, n.test, n.passes);
            if left != s {
                whole.push((n.var, s));
                vars[n.var.0 as usize] = left;
            }
        }
        whole
    }

    /// The origins of `s` whose values may pass `test` (or fail it).
    fn passing(&mut self, s: Set, test: TypeTest, passes: bool) -> Set {
        if s == Sets::EMPTY || s == Sets::FULL {
            return s;
        }
        if let Some(&s) = self.passing.get(&(s, test, passes)) {
            return s;
        }
        let all = self.sets.get(s);
        let left: Vec<Origin> = (all.iter().copied())
            .filter(|&o| self.is.passes(o, test) != Some(!passes))
            .collect();
        let left = if left.len() == all.len() {
            s
        } else {
            self.sets.make(left)
        };
        self.passing.insert((s, test, passes), left);
        left
    }

    fn define(&mut self, vars: &mut [Set], v: Var, s: Set) -> bool {
        let old = vars[v.0 as usize];
        let new = self.join(old, s);
        vars[v.0 as usize] = new;
        new != old
    }

    fn lose_all(&mut self, vars: &[Set], args: &[Var]) {
        for a in args {
            self.lose(vars[a.0 as usize]);
        }
    }

    /// Calls `func` with `args` (the first one of origin `this`, when
    /// given); what it returns.
    fn call(&mut self, f: u32, func: u32, vars: &[Set], args: &[Var], this: Option<Set>) -> Set {
        self.reach(func);
        let callee = &self.prog.funcs[func as usize];
        for (i, a) in args.iter().enumerate().take(callee.params.len()) {
            let s = match this {
                Some(this) if i == 0 => this,
                _ => vars[a.0 as usize],
            };
            if s != Sets::EMPTY {
                self.write(Cell::Param(func, i as u32), s);
            }
        }
        if callee.ret.is_some_and(|t| t.is_ref()) {
            self.read(Cell::Ret(func), f)
        } else {
            Sets::EMPTY
        }
    }

    /// The join of what `each` gives for every origin of the values of
    /// `s` (nothing for one that no value there can have: the types checked
    /// at compile time and by casts rule it out, as reading a field of a
    /// string); when some are unknown, or `each` cannot tell (`None`), `args` are
    /// lost and the result may be unknown too.
    fn each(
        &mut self,
        s: Set,
        vars: &[Set],
        args: &[Var],
        mut each: impl FnMut(&mut Self, Origin, Set) -> Option<Set>,
    ) -> Set {
        let mut all = Sets::EMPTY;
        let mut known = true;
        for &o in self.sets.get(s).iter() {
            let one = self.sets.one(o);
            // (What an unknown value holds comes from where it does.)
            if let Origin::Any(_) = o {
                known = false;
                all = self.join(all, one);
                continue;
            }
            match each(self, o, one) {
                Some(s) => all = self.join(all, s),
                None => {
                    self.lose(one);
                    known = false;
                    let other = self.sets.any(Source::Other);
                    all = self.join(all, other);
                }
            }
        }
        if !known {
            self.lose_all(vars, args);
        }
        all
    }

    /// What a cast to `to` gives for values of origin `o` (`this`).
    fn cast(&mut self, o: Origin, this: Set, to: Option<&CastTarget>) -> Set {
        let (same, made) = to.map_or((true, true), |to| self.is.cast(o, to));
        let mut s = if same { this } else { Sets::EMPTY };
        if made && matches!(o, Origin::Num | Origin::Int) {
            for number in [Origin::Num, Origin::Int] {
                let number = self.sets.one(number);
                s = self.join(s, number);
            }
        } else if made {
            self.lose(this);
            let made = self.sets.any(Source::Cast);
            s = self.join(s, made);
        }
        s
    }

    /// What function `f` gets for property `name` of `object`, for its
    /// values of origin `o` (`this`), which have it, read by its name as an
    /// interface's: `to` says how it becomes the interface's type, and for
    /// a function type the classes whose properties have it already.
    fn named(
        &mut self,
        f: u32,
        vars: &[Set],
        object: Var,
        (o, this): (Origin, Set),
        name: &str,
        (to, classes): (&DynParam, Option<&[u32]>),
    ) -> Option<Set> {
        let Origin::Class(k) = o else { return None };
        if !self.is.plain(k) || classes.is_some_and(|c| !c.contains(&k)) {
            return None;
        }
        let v = match named_getter(self.prog, k, name) {
            Some(get) => self.call(f, get, vars, &[object], Some(this)),
            None => match named_field(self.prog, k, name)? {
                (off, elem) if elem.is_ref() => self.read(Cell::Field(k, off), f),
                (_, elem) => self.sets.one(boxed(prim_of(elem).expect("a primitive"))),
            },
        };
        let DynParam::Cast(to) = to else {
            return Some(v);
        };
        if classes.is_some() {
            return Some(v);
        }
        let to = self.prog.casts.get(*to as usize);
        let mut all = Sets::EMPTY;
        for &o in self.sets.get(v).iter() {
            let one = self.sets.one(o);
            let s = self.cast(o, one, to);
            all = self.join(all, s);
        }
        Some(all)
    }

    /// The effects of `inst` of function `f`; what its result holds.
    fn inst(&mut self, f: u32, func: &Function, vars: &[Set], inst: &Inst) -> Set {
        let prog = self.prog;
        let at = |v: &Var| vars[v.0 as usize];
        let is_ref = |v: &Var| func.vars[v.0 as usize].is_ref();
        match inst {
            Inst::Const { value, .. } => match value {
                Const::Null | Const::Undefined => Sets::EMPTY,
                Const::Str(_) => self.sets.one(Origin::Str),
                Const::Bool(_) => self.sets.one(Origin::Bool),
                Const::F64(_) => self.sets.one(Origin::Num),
                Const::I32(_) | Const::I64(_) | Const::F32(_) => self.sets.one(Origin::Int),
            },
            Inst::Copy { src, .. } => at(src),
            Inst::NewObject { class, .. } => self.sets.one(Origin::Class(*class)),
            Inst::NewClosure {
                func: of, captures, ..
            } => {
                for (i, c) in captures.iter().enumerate() {
                    if is_ref(c) {
                        self.write(Cell::Capture(of.0, i as u32), at(c));
                    }
                }
                self.sets.one(Origin::Func(of.0))
            }
            Inst::CaptureGet { env, index, dst } if is_ref(dst) => {
                self.each(at(env), vars, &[], |c, o, _| match o {
                    Origin::Func(of) => Some(c.read(Cell::Capture(of, *index), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::CaptureSet { env, index, value } if is_ref(value) => {
                let v = at(value);
                self.each(at(env), vars, &[*value], |c, o, _| match o {
                    Origin::Func(of) => {
                        c.write(Cell::Capture(of, *index), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::BoxGet { dst, boxed } if is_ref(dst) => {
                self.each(at(boxed), vars, &[], |c, o, _| match o {
                    Origin::Box(b) => Some(c.read(Cell::Boxed(b), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::BoxSet { boxed, value } if is_ref(value) => {
                let v = at(value);
                self.each(at(boxed), vars, &[*value], |c, o, _| match o {
                    Origin::Box(b) => {
                        c.write(Cell::Boxed(b), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::GlobalGet { global, dst } if is_ref(dst) => self.read(Cell::Global(*global), f),
            Inst::GlobalSet { global, src } if is_ref(src) => {
                self.write(Cell::Global(*global), at(src));
                Sets::EMPTY
            }
            Inst::Call { func, args, .. } => self.call(f, func.0, vars, args, None),
            Inst::CallClosure { args, .. } => {
                self.each(at(&args[0]), vars, args, |c, o, this| match o {
                    Origin::Func(of) => Some(c.call(f, of, vars, args, Some(this))),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::CallVirtual { slot, args, .. } => {
                self.each(at(&args[0]), vars, args, |c, o, this| {
                    let Origin::Class(k) = o else {
                        return Some(Sets::EMPTY);
                    };
                    Some(match prog.classes[k as usize].vtable.get(*slot as usize) {
                        Some(m) => c.call(f, m.0, vars, args, Some(this)),
                        None => Sets::EMPTY,
                    })
                })
            }
            Inst::CallIface {
                iface,
                method,
                args,
                ..
            } => {
                let meta = &prog.ifaces[*iface as usize];
                let name = meta.methods.get(*method as usize);
                if let Some(ret) = name.and_then(|m| m.ret.as_ref()) {
                    if self.by_name(at(&args[0]), *iface) {
                        self.run_cast(ret);
                    }
                }
                let name = name.map_or("", |m| m.name.as_str());
                let sets = name.starts_with("set#");
                if sets && meta.open && self.sets.unknown(at(&args[0])) {
                    self.write_named(&name["set#".len()..]);
                }
                self.each(at(&args[0]), vars, args, |c, o, this| {
                    let Origin::Class(k) = o else { return None };
                    // (By its name.)
                    let Some(&t) = c.itables.get(&(k, *iface)) else {
                        if sets {
                            c.rewrite(this);
                        }
                        let name = name.strip_prefix("get#")?;
                        let Some(k) = c.lacking(o, name) else {
                            let m = meta.methods.get(*method as usize)?;
                            let to = (m.ret.as_ref()?, m.classes.as_deref());
                            return c.named(f, vars, args[0], (o, this), name, to);
                        };
                        let name = c.name(name);
                        return Some(c.read(Cell::Absent(k, name), f));
                    };
                    let m = *prog.itables[t].methods.get(*method as usize)?;
                    Some(c.call(f, m.0, vars, args, Some(this)))
                })
            }
            Inst::FieldGet {
                dst,
                object,
                offset,
                class,
                ..
            } if is_ref(dst) => {
                let mut all = Sets::EMPTY;
                let mut unknown = false;
                for &o in self.sets.get(at(object)).iter() {
                    let s = match o {
                        // (One of the lost objects.)
                        Origin::Any(_) if std::mem::replace(&mut unknown, true) => continue,
                        Origin::Any(_) if *class == NO_CLASS => self.sets.one(o),
                        Origin::Any(_) => self.read_lost(*class, *offset, f),
                        Origin::Class(k) if self.same_field(*class, k, *offset) => {
                            self.read(Cell::Field(k, *offset), f)
                        }
                        _ => continue,
                    };
                    all = self.join(all, s);
                }
                all
            }
            Inst::FieldSet {
                object,
                offset,
                value,
                class,
                ..
            } if is_ref(value) => {
                let v = self.held(at(value), self.field_type(*class, *offset));
                if self.sets.unknown(at(object)) {
                    self.stray((*class, *offset), v, func.name.ends_with(".constructor"));
                }
                self.each(at(object), vars, &[*value], |c, o, _| match o {
                    Origin::Class(k) if c.same_field(*class, k, *offset) => {
                        c.write(Cell::Field(k, *offset), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::IfaceGet {
                object,
                iface,
                member,
                dst,
                ..
            } => {
                let get = is_ref(dst);
                if self.by_name(at(object), *iface) {
                    if let Some(m) = prog.ifaces[*iface as usize].fields.get(*member as usize) {
                        self.run_cast(&m.cast);
                    }
                }
                self.each(at(object), vars, &[], |c, o, this| {
                    let cell = match c.member(o, *iface, *member) {
                        Some((k, off, _)) if off != ABSENT_FIELD => Cell::Field(k, off),
                        // (By its name.)
                        _ => {
                            let meta = &prog.ifaces[*iface as usize];
                            let m = meta.fields.get(*member as usize)?;
                            let Some(k) = c.lacking(o, &m.name) else {
                                let to = (&m.cast, m.classes.as_deref());
                                return c.named(f, vars, *object, (o, this), &m.name, to);
                            };
                            Cell::Absent(k, c.name(&m.name))
                        }
                    };
                    Some(if get { c.read(cell, f) } else { Sets::EMPTY })
                })
            }
            Inst::IfaceSet {
                object,
                iface,
                member,
                value,
                ..
            } => {
                let v = if is_ref(value) {
                    at(value)
                } else {
                    Sets::EMPTY
                };
                if self.sets.unknown(at(object)) {
                    self.iface_stray(*iface, *member, v);
                }
                self.each(at(object), vars, &[*value], |c, o, this| {
                    match c.member(o, *iface, *member) {
                        Some((k, off, _)) if off != ABSENT_FIELD => {
                            c.write(Cell::Field(k, off), v);
                            Some(Sets::EMPTY)
                        }
                        // (By its name.)
                        _ => {
                            c.rewrite(this);
                            None
                        }
                    }
                })
            }
            Inst::DynGet { object, name, .. } => {
                let name = prog.strings[name.0 as usize].as_str();
                self.each(at(object), vars, &[], |c, o, this| {
                    let Origin::Class(k) = o else { return None };
                    if let Some(k) = c.lacking(o, name) {
                        let name = c.name(name);
                        return Some(c.read(Cell::Absent(k, name), f));
                    }
                    if let Some(get) = named_getter(prog, k, name) {
                        return Some(c.call(f, get, vars, &[*object], Some(this)));
                    }
                    let (off, elem) = named_field(prog, k, name)?;
                    Some(match elem {
                        _ if elem.is_ref() => c.read(Cell::Field(k, off), f),
                        _ => c.sets.one(boxed(prim_of(elem).expect("a primitive"))),
                    })
                })
            }
            Inst::ArrayNew { items, ty, .. } => {
                for v in items {
                    if is_ref(v) {
                        self.write(Cell::Elem(*ty), at(v));
                    }
                }
                self.sets.one(Origin::Array(*ty))
            }
            Inst::ArrayGet { dst, array, .. } | Inst::ArrayPop { dst, array, .. }
                if is_ref(dst) =>
            {
                self.each(at(array), vars, &[], |c, o, _| match o {
                    Origin::Array(t) => Some(c.read(Cell::Elem(t), f)),
                    _ => Some(Sets::EMPTY),
                })
            }
            Inst::ArraySet {
                array, value, ty, ..
            }
            | Inst::ArrayPush {
                array, value, ty, ..
            } if is_ref(value) => {
                let v = self.held(at(value), self.elem_type(*ty));
                if self.sets.unknown(at(array)) {
                    self.stray_elem(*ty, v);
                }
                self.each(at(array), vars, &[*value], |c, o, _| match o {
                    Origin::Array(t) => {
                        c.write(Cell::Elem(t), v);
                        Some(Sets::EMPTY)
                    }
                    _ => Some(Sets::EMPTY),
                })
            }
            // (The value itself, or a new one made of what is in it.)
            Inst::CheckedCast { src, dst, target } if is_ref(dst) => {
                let to = prog.casts.get(*target as usize);
                if self.sets.unknown(at(src)) {
                    self.run_cast(&DynParam::Cast(*target));
                }
                self.each(at(src), vars, &[], |c, o, this| Some(c.cast(o, this, to)))
            }
            Inst::Concat { .. }
            | Inst::StrIndex { .. }
            | Inst::StrCodePointStr { .. }
            | Inst::TypeOf { .. } => self.sets.one(Origin::Str),
            Inst::BoxPrim { kind, .. } => self.sets.one(boxed(*kind)),
            Inst::Convert { src, dst, .. } => {
                // (Text of an object: its `toString`.)
                if is_ref(src) && is_ref(dst) {
                    self.lose(at(src));
                }
                self.sets.one(Origin::Str)
            }
            Inst::Intrinsic {
                op: Intrinsic::AnyDefine | Intrinsic::AnyDelete,
                args,
                ..
            } => {
                self.extend(at(&args[0]));
                self.lose_all(vars, &args[1..]);
                Sets::EMPTY
            }
            Inst::Intrinsic { op, args, .. } => match intrinsic(*op) {
                Keeps::Nothing if op.returns_ref() => self.sets.one(Origin::Str),
                Keeps::Nothing => Sets::EMPTY,
                Keeps::Names => self.sets.any(Source::Runtime),
                Keeps::All => {
                    self.lose_all(vars, args);
                    self.sets.any(Source::Runtime)
                }
            },
            Inst::DictNew { values, .. } => {
                self.lose_all(vars, values);
                self.sets.any(Source::Dict)
            }
            Inst::DictSet { dict, value, .. } => {
                self.lose_all(vars, &[*dict, *value]);
                Sets::EMPTY
            }
            Inst::DictGet { dict, .. } | Inst::DictKeys { dict, .. } => {
                self.lose(at(dict));
                self.sets.any(Source::Dict)
            }
            Inst::CallHost { args, .. } => {
                for a in args {
                    self.hand(at(a));
                }
                self.sets.any(Source::Host)
            }
            Inst::DynCall {
                callee, args, name, ..
            } => {
                if name.is_some_and(|n| prog.strings[n.0 as usize] == crate::DYN_SET_NAME) {
                    self.rewrite(at(callee));
                }
                self.lose(at(callee));
                self.lose_all(vars, args);
                self.sets.any(Source::Dynamic)
            }
            Inst::DynIndex { object, .. } => {
                self.lose(at(object));
                self.sets.any(Source::Dynamic)
            }
            // (Primitives, and what neither stores nor makes references.)
            Inst::CaptureGet { .. }
            | Inst::CaptureSet { .. }
            | Inst::BoxNew { .. }
            | Inst::BoxGet { .. }
            | Inst::BoxSet { .. }
            | Inst::GlobalGet { .. }
            | Inst::GlobalSet { .. }
            | Inst::FieldGet { .. }
            | Inst::FieldSet { .. }
            | Inst::ArrayGet { .. }
            | Inst::ArrayPop { .. }
            | Inst::ArraySet { .. }
            | Inst::ArrayPush { .. }
            | Inst::CheckedCast { .. }
            | Inst::Unary { .. }
            | Inst::Math { .. }
            | Inst::Binary { .. }
            | Inst::Compare { .. }
            | Inst::StrLen { .. }
            | Inst::StrCodeUnit { .. }
            | Inst::StrCharLen { .. }
            | Inst::ToIndex { .. }
            | Inst::ArrayTag { .. }
            | Inst::ArrayStoreCheck { .. }
            | Inst::ArrayLen { .. }
            | Inst::InstanceOf { .. }
            | Inst::UnboxPrim { .. }
            | Inst::TypeTest { .. }
            | Inst::ValueEq { .. }
            | Inst::CheckNonNull { .. }
            | Inst::DictDelete { .. }
            | Inst::DictHas { .. } => Sets::EMPTY,
        }
    }

    /// Whether an object the program's types take for a `class` may be a `k`,
    /// and `offset` that of a field: `k` is `class` or a subclass (instances
    /// of a generic class do not stand for each other).
    fn same_field(&self, class: u32, k: u32, offset: u32) -> bool {
        let there = self.families.get(k, offset);
        if there.is_none() || class == NO_CLASS {
            return there.is_some();
        }
        let literal = |k: u32| self.prog.classes[k as usize].kind == ClassKind::ObjectLiteral;
        self.is.instances[class as usize].binary_search(&k).is_ok()
            // (Object types are told apart by their fields.)
            || literal(class) && literal(k) && there == self.families.get(class, offset)
    }

    /// What reading field `off` of an unknown object that is a `class` gives,
    /// for function `f`.
    fn read_lost(&mut self, class: u32, off: u32, f: u32) -> Set {
        let Some(field) = self.families.get(class, off) else {
            return self.sets.any(Source::Runtime);
        };
        let c = Cell::Lost(class, off);
        if !self.cells.contains_key(&c) {
            let i = self.cell(c);
            self.lost_reads.entry(field).or_default().push(class);
            for n in 0..self.families.members[field as usize].len() {
                let k = self.families.members[field as usize][n];
                if self.lost.contains(&Origin::Class(k)) && self.same_field(class, k, off) {
                    let at = self.cell(Cell::Field(k, off));
                    let s = self.places[at as usize].set;
                    self.write_place(i, s);
                }
            }
        }
        self.read(c, f)
    }

    /// The type of the field of class `k` ([`NO_CLASS`]: not known) at
    /// `offset`, when it says what it holds.
    fn field_type(&self, k: u32, offset: u32) -> Option<&'p CastTarget> {
        let class = self.prog.classes.get(k as usize)?;
        let i = class.fields.iter().position(|f| f.0 == offset)?;
        match class.field_casts.get(i)? {
            DynParam::Cast(c) => self.prog.casts.get(*c as usize),
            DynParam::Any | DynParam::Unsupported => None,
        }
    }

    /// Where objects of origin `o` have field `member` of interface
    /// `iface`: their class, the offset and the representation.
    fn member(&self, o: Origin, iface: u32, member: u32) -> Option<(u32, u32, ElemKind)> {
        let Origin::Class(k) = o else { return None };
        let t = *self.itables.get(&(k, iface))?;
        let &(off, elem) = self.prog.itables[t].fields.get(member as usize)?;
        Some((k, off, elem))
    }

    /// Whether members of interface `iface` may be read by their names in
    /// values of `s`.
    fn by_name(&self, s: Set, iface: u32) -> bool {
        self.sets.get(s).iter().any(|&o| match o {
            Origin::Class(k) => !self.itables.contains_key(&(k, iface)),
            _ => true,
        })
    }

    /// The class of an object of origin `o` when it has no member `name`:
    /// neither a field nor an accessor or a method. (Such a property is
    /// `undefined`, unless reflection adds it, to an object it gets.)
    fn lacking(&self, o: Origin, name: &str) -> Option<u32> {
        let Origin::Class(k) = o else { return None };
        let kind = &self.prog.classes[k as usize].kind;
        let plain = matches!(kind, ClassKind::Plain | ClassKind::ObjectLiteral);
        // (`toString` and the others every object has.)
        (plain && !self.members[k as usize].contains(name) && !OBJECT_MEMBERS.contains(&name))
            .then_some(k)
    }

    /// What `each` gives for every origin of `s`, when it is the same.
    fn same<T: PartialEq>(&self, s: Set, each: impl Fn(Origin) -> Option<T>) -> Option<T> {
        let set = self.sets.get(s);
        let (first, rest) = set.split_first()?;
        let first = each(*first)?;
        rest.iter()
            .all(|&o| each(o).as_ref() == Some(&first))
            .then_some(first)
    }

    /// Whether all origins of `s` (at least one) pass `test`; `None` when it
    /// is not known.
    fn all(&self, s: Set, test: impl Fn(Origin) -> Option<bool>) -> Option<bool> {
        self.same(s, test)
    }

    /// The instructions of function `i` that become others: their blocks,
    /// their positions there, and the others; and where blocks end, as what
    /// follows cannot run.
    #[allow(clippy::type_complexity)]
    fn resolve(&mut self, i: u32) -> (Vec<(u32, u32, New)>, Vec<(u32, u32)>) {
        let f = &self.prog.funcs[i as usize];
        let mut changes = Vec::new();
        let mut cuts = Vec::new();
        let Some(live) = self.live[i as usize].clone() else {
            return (
                changes,
                (0..f.blocks.len() as u32).map(|b| (b, 0)).collect(),
            );
        };
        let mut vars = self.vars[i as usize].clone();
        let narrowed = self.narrowed.get(&i).cloned();
        let once = |v: Var| {
            let defs = f.blocks.iter().flat_map(|b| &b.insts);
            defs.filter(|i| i.def() == Some(v)).count() == 1
        };
        // The variables `undefined` was assigned to.
        let mut undefined: Vec<Var> = Vec::new();
        for (b, block) in f.blocks.iter().enumerate() {
            if !live[b] {
                cuts.push((b as u32, 0));
                continue;
            }
            let says = narrowed.as_ref().map_or(&[][..], |n| &n[b]);
            let whole = self.narrow(&mut vars, says);
            if impossible(&vars, says) {
                cuts.push((b as u32, 0));
                widen(&mut vars, whole);
                continue;
            }
            for (k, inst) in block.insts.iter().enumerate() {
                if let Some(before) = self.ends(f, &vars, inst) {
                    cuts.push((b as u32, k as u32 + u32::from(!before)));
                    if let Some(check) = checks(inst) {
                        changes.push((b as u32, k as u32, check.into()));
                    }
                    break;
                }
                let new = match *inst {
                    Inst::CheckedCast { dst, src, target }
                        if undefined.contains(&src) && once(src) =>
                    {
                        self.cast_undefined(f, dst, src, target)
                    }
                    _ => self.resolved(f, &vars, inst),
                };
                let last = new.as_ref().map_or(Some(inst), |new| new.insts.last());
                if let Some(&Inst::Const {
                    dst,
                    value: Const::Undefined,
                }) = last
                {
                    undefined.push(dst);
                }
                if let Some(new) = new {
                    changes.push((b as u32, k as u32, new));
                } else if self.throws(i, block, k) {
                    cuts.push((b as u32, k as u32 + 1));
                    break;
                }
            }
            widen(&mut vars, whole);
        }
        (changes, cuts)
    }

    /// The cast of `src`, which is `undefined`, to `target`, if it takes it.
    fn cast_undefined(&self, f: &Function, dst: Var, src: Var, target: u32) -> Option<New> {
        let mut to = self.prog.casts.get(target as usize)?;
        while let CastTarget::Rec(i) = to {
            to = &self.prog.casts[*i as usize];
        }
        let takes = match to {
            CastTarget::Undefined
            | CastTarget::OrNullish {
                undefined: true, ..
            } => true,
            CastTarget::Prim(PrimKind::F64 | PrimKind::Bool) => {
                return Some(Inst::UnboxPrim { dst, src }.into());
            }
            to => inner_cast(to).1,
        };
        (takes && f.vars[dst.0 as usize].is_ref()).then(|| Inst::Copy { dst, src }.into())
    }

    /// Whether no closure of `func` can have property `name`.
    fn func_lacks(&self, func: u32, name: &str) -> bool {
        let named = || (self.names.get(name)).is_some_and(|n| self.named.contains(n));
        !FUNCTION_MEMBERS.contains(&name)
            && !OBJECT_MEMBERS.contains(&name)
            && !self.extended_funcs.contains(&func)
            && !((self.extends_lost || named()) && self.lost.contains(&Origin::Func(func)))
    }

    /// Whether `v` holds a value (not `null` nor `undefined`) after the
    /// first `end` instructions of a block: a new one, or what functions
    /// that only return such ones give.
    fn holds(&self, f: u32, block: &crate::Block, end: usize, v: Var, deep: bool) -> bool {
        let func = &self.prog.funcs[f as usize];
        if func.is_non_null(v) {
            return true;
        }
        let Some(k) = block.insts[..end].iter().rposition(|i| i.def() == Some(v)) else {
            return false;
        };
        let returns = |g: u32| {
            let blocks = &self.prog.funcs[g as usize].blocks;
            !deep
                && blocks.iter().all(|b| match b.term {
                    Terminator::Return(Some(v)) => self.holds(g, b, b.insts.len(), v, true),
                    Terminator::Return(None) => false,
                    _ => true,
                })
        };
        match &block.insts[k] {
            Inst::Copy { src, .. } => self.holds(f, block, k, *src, deep),
            Inst::Call { func, .. } => returns(func.0),
            Inst::CallClosure { args, .. } => {
                let of = self.sets.get(self.vars[f as usize][args[0].0 as usize]);
                !of.is_empty() && (of.iter()).all(|o| matches!(*o, Origin::Func(g) if returns(g)))
            }
            inst => crate::nullcheck::makes_non_null(inst, &|_| false),
        }
    }

    /// Whether `inst` always throws: a cast of values none of which it takes.
    fn throws(&self, f: u32, block: &crate::Block, k: usize) -> bool {
        let Inst::CheckedCast { src, target, .. } = block.insts[k] else {
            return false;
        };
        let of = self.sets.get(self.vars[f as usize][src.0 as usize]);
        let Some(to) = self.prog.casts.get(target as usize) else {
            return false;
        };
        !of.is_empty()
            && of.iter().all(|&o| self.is.cast(o, to) == (false, false))
            && self.holds(f, block, k, src, false)
    }

    /// The array type of the elements a rest parameter cast to `to` holds,
    /// and the cast of each.
    fn rest_type(&self, to: Option<&CastTarget>) -> Option<(u32, Option<u32>)> {
        let prog = self.prog;
        let mut fits = (prog.array_types.iter().enumerate()).filter_map(|(i, t)| {
            let cast = match to {
                None | Some(CastTarget::Array(None)) => (t.name == "any[]").then_some(None)?,
                Some(CastTarget::Array(Some(of))) => match (t.check, prim_of(t.elem)) {
                    (Some(check), _) if t.index_checks.is_empty() => {
                        (prog.casts[check as usize] == **of).then_some(Some(check))?
                    }
                    (None, Some(p)) if **of == CastTarget::Prim(p) => {
                        Some(prog.casts.iter().position(|c| c == &**of)? as u32)
                    }
                    _ => return None,
                },
                _ => return None,
            };
            Some((i as u32, cast))
        });
        let found = fits.next()?;
        fits.next().is_none().then_some(found)
    }

    /// What calling `func` does.
    fn how(&self, func: u32) -> How {
        match self.gets[func as usize] {
            Some((off, elem)) => How::Field(off, elem),
            None => How::Call(self.same_code[func as usize]),
        }
    }

    /// What `inst` of function `f` is, with what is known of its operands.
    fn resolved(&self, f: &Function, vars: &[Set], inst: &Inst) -> Option<New> {
        let prog = self.prog;
        let at = |v: Var| vars[v.0 as usize];
        let ty = |v: Var| f.vars[v.0 as usize];
        // (Any reference is one of a string, to the machine.)
        let like = |a: MTy, b: MTy| a == b || a.is_ref() && b.is_ref();
        // (`new`: the types of new variables, see [`New`].)
        let call_to = |dst: Option<(Var, MTy)>, func: u32, args: &[Var], new: &[MTy]| {
            let ty = |v: Var| match f.vars.get(v.0 as usize) {
                Some(&t) => t,
                None => new[(u32::MAX - v.0) as usize],
            };
            let g = &prog.funcs[func as usize];
            let fits = args.len() == g.params.len()
                && args
                    .iter()
                    .zip(&g.params)
                    .all(|(&a, p)| like(ty(a), g.vars[p.0 as usize]))
                && dst.is_none_or(|d| g.ret.is_some_and(|r| like(r, d.1)));
            let dst = dst.map(|d| d.0);
            fits.then(|| Inst::Call {
                dst,
                func: FuncId(func),
                args: args.to_vec(),
            })
        };
        let call = |dst: Option<Var>, func: u32, args: &[Var]| {
            call_to(dst.map(|d| (d, ty(d))), func, args, &[])
        };
        // Whether every value `held` holds is as a cast to `to` makes it.
        let kept = |held: Cell, to: &CastTarget| {
            // (Unboxed.)
            if matches!(to, CastTarget::Prim(_)) {
                return false;
            }
            // (What its own type says it holds.)
            if let Cell::Field(k, off) = held {
                if self.field_type(k, off).is_some_and(|from| fits(from, to)) {
                    return true;
                }
            }
            let (inner, nullish) = inner_cast(to);
            nullish
                && self.cells.get(&held).is_some_and(|&held| {
                    let held = self.sets.get(self.places[held as usize].set);
                    held.iter().all(|&o| self.is.keeps(o, inner))
                })
        };
        // What the cast of a value read or returned as `any` is to be: `to`,
        // or nothing when all the values are kept.
        let cast = |held: Cell, to: &DynParam| match to {
            DynParam::Any => Some(None),
            DynParam::Cast(i) => Some((!kept(held, prog.casts.get(*i as usize)?)).then_some(*i)),
            DynParam::Unsupported => None,
        };
        // What reading property `name` of an object of class `k` by its name
        // as an interface's does, and the cast of what it gives.
        // (`adapter`: of a function type, for objects of other classes.)
        let named =
            |k: u32, name: &str, to: &DynParam, classes: Option<&[u32]>, adapter: Option<u32>| {
                if !self.is.plain(k) {
                    return None;
                }
                if classes.is_some_and(|c| !c.contains(&k)) {
                    // (Not of `null`.)
                    let (off, elem) =
                        named_field(prog, k, name).filter(|f| f.1 == ElemKind::Ref)?;
                    return Some((How::Adapted(off, elem, adapter?), None));
                }
                let (how, held) = match named_getter(prog, k, name) {
                    Some(get) => (self.how(get), Cell::Ret(get)),
                    None => {
                        let (off, elem) = named_field(prog, k, name)?;
                        (How::Field(off, elem), Cell::Field(k, off))
                    }
                };
                if classes.is_some() {
                    return Some((how, None));
                }
                Some((how, cast(held, to)?))
            };
        // The function that field `at` of objects of class `k` holds, when
        // it is one.
        let held = |k: u32, at: u32| {
            let cell = self.cells.get(&Cell::Field(k, at))?;
            match self.sets.get(self.places[*cell as usize].set)[..] {
                [Origin::Func(func)] => Some(func),
                _ => None,
            }
        };
        // The arguments of a call of `func` as one through `any` passes them:
        // converted, extra ones dropped, missing ones `undefined`. `args`
        // are given without `this`, `from` telling how each becomes `any`.
        let passed =
            |new: &mut New, func: u32, this: Var, args: &[Var], from: &dyn Fn(usize) -> DynRet| {
                let func = &prog.funcs[func as usize];
                let sig = &func.dyn_sig;
                if sig.params.len() != func.params.len() {
                    return None;
                }
                let last = sig.params.len() - 1;
                let mut all = vec![this];
                for (i, to) in sig.params.iter().enumerate().skip(1) {
                    if sig.rest && i == last {
                        let (ty, cast) = self.rest_type(match *to {
                            DynParam::Any => None,
                            DynParam::Cast(i) => Some(&prog.casts[i as usize]),
                            DynParam::Unsupported => return None,
                        })?;
                        let elem = prog.array_types[ty as usize].elem;
                        let mut items = Vec::new();
                        for (i, &a) in args.iter().enumerate().skip(last - 1) {
                            let mut v = a;
                            if let DynRet::Prim(kind) = from(i) {
                                let dst = new.var(MTy::Ref);
                                new.insts.push(Inst::BoxPrim { dst, kind, src: v });
                                v = dst;
                            }
                            if let Some(target) = cast {
                                let dst = new.var(prim_of(elem).map_or(MTy::Ref, prim_type));
                                new.insts.push(Inst::CheckedCast {
                                    dst,
                                    src: v,
                                    target,
                                });
                                v = dst;
                            }
                            items.push(v);
                        }
                        let dst = new.var(MTy::Ref);
                        new.insts.push(Inst::ArrayNew {
                            dst,
                            elem,
                            items,
                            ty,
                        });
                        all.push(dst);
                        continue;
                    }
                    let mut v = match args.get(i - 1) {
                        Some(&a) => a,
                        None => {
                            let dst = new.var(MTy::Ref);
                            let value = Const::Undefined;
                            new.insts.push(Inst::Const { dst, value });
                            dst
                        }
                    };
                    let prim = args.get(i - 1).and_then(|_| match from(i - 1) {
                        DynRet::Prim(p) => Some(p),
                        _ => None,
                    });
                    let target = match *to {
                        DynParam::Any => None,
                        DynParam::Cast(i) => Some(i),
                        DynParam::Unsupported => return None,
                    };
                    let to = target.map(|i| &prog.casts[i as usize]);
                    match prim {
                        Some(p) if to == Some(&CastTarget::Prim(p)) => {
                            all.push(v);
                            continue;
                        }
                        Some(kind) => {
                            let dst = new.var(MTy::Ref);
                            new.insts.push(Inst::BoxPrim { dst, kind, src: v });
                            v = dst;
                        }
                        None => {}
                    }
                    if let (Some(target), Some(to)) = (target, to) {
                        let (inner, nullish) = inner_cast(to);
                        let kept = prim.is_none()
                            && !matches!(to, CastTarget::Prim(_))
                            && nullish
                            && args.get(i - 1).is_some_and(|&a| {
                                self.sets
                                    .get(at(a))
                                    .iter()
                                    .all(|&o| self.is.keeps(o, inner))
                            });
                        if !kept {
                            let dst = new.var(func.vars[func.params[i].0 as usize]);
                            new.insts.push(Inst::CheckedCast {
                                dst,
                                src: v,
                                target,
                            });
                            v = dst;
                        }
                    }
                    all.push(v);
                }
                Some(all)
            };
        // Calling method `name` of an object of class `k`.
        let method = |k: u32, name: &str| {
            let class = &prog.classes[k as usize];
            if !self.is.plain(k) {
                return None;
            }
            let (how, func) = match class.methods.iter().find(|m| m.0 == name) {
                Some(&(_, slot)) => {
                    let func = class.vtable.get(slot as usize)?.0;
                    (self.how(func), func)
                }
                None => {
                    let i = (class.field_names.iter()).position(|n| {
                        n.strip_prefix(name)
                            .is_some_and(|r| ["", "#fn"].contains(&r))
                    })?;
                    let (off, elem) = class.fields[i];
                    let func = held(k, off).filter(|_| elem.is_ref())?;
                    (How::Held(off, elem, self.same_code[func as usize]), func)
                }
            };
            Some((how, Cell::Ret(func)))
        };
        // What the calls of `any` do for a value of origin `o`.
        let called = |o: Origin, name: Option<&str>| match (o, name) {
            (Origin::Class(k), Some(name)) => method(k, name).map(|h| h.0),
            (Origin::Class(k), None) => {
                let (off, elem) = named_field(prog, k, "#call").filter(|_| self.is.plain(k))?;
                Some(How::Held(off, elem, self.same_code[held(k, off)? as usize]))
            }
            (Origin::Func(func), None) => Some(How::Call(self.same_code[func as usize])),
            _ => None,
        };
        let place = |object: Var, iface: u32, member: u32, v: Var| {
            let (off, elem) = self.same(at(object), |o| {
                self.member(o, iface, member)
                    .map(|(_, off, elem)| (off, elem))
            })?;
            (off != ABSENT_FIELD && crate::devirt::elem_matches_mty(elem, ty(v)))
                .then_some((off, elem))
        };
        // The instructions that do `how` with `args`, and cast what it gives
        // (`None`: it is of the type of `dst`, `Some(None)`: `any`).
        type Passes<'a> = Option<&'a dyn Fn(usize) -> DynRet>;
        let does =
            |how: How, dst: Option<Var>, args: &[Var], passes: Passes, to: Option<Option<u32>>| {
                let mut new = New::default();
                // (`passes`: as `any`.)
                let pass = |new: &mut New, func: u32, this: Var| match passes {
                    Some(from) => passed(new, func, this, &args[1..], from),
                    None => Some([&[this], &args[1..]].concat()),
                };
                // (What it gives, to be boxed.)
                let from = match how {
                    How::Field(_, elem) => prim_of(elem),
                    How::Call(func) | How::Held(_, _, func) | How::Adapted(_, _, func) => {
                        let func = &prog.funcs[func as usize];
                        match (func.ret.and_then(MTy::prim), func.dyn_sig.ret) {
                            (Some(_), DynRet::Prim(p)) => Some(p),
                            (Some(_), _) if to.is_some() => return None,
                            _ => None,
                        }
                    }
                };
                let cast = to.flatten();
                let boxed = from.filter(|_| match (cast, dst) {
                    (_, None) => false,
                    // (The same primitive.)
                    (_, Some(d)) if !ty(d).is_ref() => false,
                    _ => to.is_some(),
                });
                let direct = match (boxed, cast) {
                    (None, None) => true,
                    (None, Some(cast)) => {
                        from.is_some_and(|p| prog.casts[cast as usize] == CastTarget::Prim(p))
                    }
                    _ => false,
                };
                let result = match dst {
                    Some(d) if direct => Some((d, ty(d))),
                    Some(_) => {
                        let of = boxed.map_or(MTy::Ref, prim_type);
                        Some((new.var(of), of))
                    }
                    None => None,
                };
                match how {
                    How::Call(func) => {
                        let args = pass(&mut new, func, args[0])?;
                        let call = call_to(result, func, &args, &new.vars)?;
                        new.insts.push(call);
                    }
                    How::Field(offset, elem) => {
                        let (dst, of) = result?;
                        if !crate::devirt::elem_matches_mty(elem, of) {
                            return None;
                        }
                        new.insts.push(Inst::FieldGet {
                            dst,
                            object: args[0],
                            offset,
                            elem,
                            class: NO_CLASS,
                        });
                    }
                    How::Held(offset, elem, func) | How::Adapted(offset, elem, func) => {
                        let src = new.var(MTy::Ref);
                        new.insts.push(Inst::FieldGet {
                            dst: src,
                            object: args[0],
                            offset,
                            elem,
                            class: NO_CLASS,
                        });
                        if matches!(how, How::Held(..)) {
                            new.insts.push(Inst::CheckNonNull {
                                src,
                                op: NullOp::Call,
                                key: NullKey::None,
                            });
                        }
                        let args = pass(&mut new, func, src)?;
                        let call = call_to(result, func, &args, &new.vars)?;
                        new.insts.push(call);
                    }
                }
                let (Some(dst), Some((mut src, _))) = (dst, result) else {
                    return Some(new);
                };
                if let Some(kind) = boxed {
                    let dst = match cast {
                        Some(_) => new.var(MTy::Ref),
                        None => dst,
                    };
                    new.insts.push(Inst::BoxPrim { dst, kind, src });
                    src = dst;
                }
                if let (false, Some(target)) = (direct, cast) {
                    new.insts.push(Inst::CheckedCast { dst, src, target });
                }
                Some(new)
            };
        let doing = |how: How, dst: Option<Var>, args: &[Var], to: Option<Option<u32>>| {
            does(how, dst, args, None, to)
        };
        // The same for objects of several classes: one way, and the cast if
        // some need it.
        let one = |s: Set, each: &dyn Fn(Origin) -> Option<(How, Option<u32>)>| {
            let cast = std::cell::Cell::new(None);
            let how = self.same(s, |o| {
                let (how, to) = each(o)?;
                cast.set(cast.get().or(to));
                Some(how)
            })?;
            Some((how, cast.get()))
        };
        // The check that `v` is not null, if it may be.
        let checked = |mut new: New| {
            let check = checks(inst).filter(|c| match c {
                Inst::CheckNonNull { src, .. } => !f.is_non_null(*src),
                _ => true,
            });
            new.insts.splice(0..0, check);
            new
        };
        // (A property none of the objects can have.)
        let missing = |object: Var, name: &str, cast: &DynParam| {
            let undefined = match cast {
                DynParam::Any | DynParam::Unsupported => true,
                DynParam::Cast(i) => matches!(
                    prog.casts.get(*i as usize),
                    Some(CastTarget::OrNullish {
                        undefined: true,
                        ..
                    })
                ),
            };
            undefined
                && self.same(at(object), |o| {
                    if let Origin::Func(func) = o {
                        return self.func_lacks(func, name).then_some(());
                    }
                    let k = self.lacking(o, name)?;
                    let name = self.names.get(name).copied();
                    (!self.may_have(k, name)).then_some(())
                }) == Some(())
        };
        let new: Inst = match *inst {
            Inst::IfaceGet {
                dst,
                object,
                iface,
                member,
                ..
            } if ty(dst).is_ref()
                && (prog.ifaces[iface as usize].fields.get(member as usize))
                    .is_some_and(|m| missing(object, &m.name, &m.cast)) =>
            {
                Inst::Const {
                    dst,
                    value: Const::Undefined,
                }
            }
            Inst::CallIface {
                dst: Some(dst),
                iface,
                method,
                ref args,
            } if ty(dst).is_ref()
                && (prog.ifaces[iface as usize].methods.get(method as usize)).is_some_and(
                    |m| {
                        (m.name.strip_prefix("get#").zip(m.ret.as_ref()))
                            .is_some_and(|(name, cast)| missing(args[0], name, cast))
                    },
                ) =>
            {
                Inst::Const {
                    dst,
                    value: Const::Undefined,
                }
            }
            Inst::IfaceGet {
                dst,
                object,
                iface,
                member,
                ..
            } => {
                let m = prog.ifaces[iface as usize].fields.get(member as usize)?;
                let by_name = std::cell::Cell::new(false);
                let (how, cast) = one(at(object), &|o| match (o, self.member(o, iface, member)) {
                    (_, Some((_, off, elem))) if off != ABSENT_FIELD => {
                        Some((How::Field(off, elem), None))
                    }
                    (Origin::Class(k), _) => {
                        by_name.set(m.classes.is_none());
                        named(k, &m.name, &m.cast, m.classes.as_deref(), m.adapter)
                    }
                    _ => None,
                })?;
                return doing(how, Some(dst), &[object], by_name.get().then_some(cast));
            }
            Inst::IfaceSet {
                object,
                iface,
                member,
                value,
                ..
            } => {
                let (offset, elem) = place(object, iface, member, value)?;
                Inst::FieldSet {
                    object,
                    offset,
                    value,
                    elem,
                    class: NO_CLASS,
                }
            }
            Inst::DynGet {
                dst, object, name, ..
            } => {
                let name = prog.strings[name.0 as usize].as_str();
                if missing(object, name, &DynParam::Any) {
                    let value = Const::Undefined;
                    return Some(checked(Inst::Const { dst, value }.into()));
                }
                let (how, _) = one(at(object), &|o| match o {
                    Origin::Class(k) => named(k, name, &DynParam::Any, None, None),
                    _ => None,
                })?;
                return doing(how, Some(dst), &[object], Some(None)).map(checked);
            }
            Inst::DynCall {
                dst,
                callee,
                name,
                ref args,
            } => {
                let name = name.map(|n| prog.strings[n.0 as usize].as_str());
                let (how, _) = one(at(callee), &|o| Some((called(o, name)?, None)))?;
                let from: Passes = Some(&|_| DynRet::Ref);
                let mut all = vec![callee];
                all.extend(args);
                let gives = |func: u32| prog.funcs[func as usize].ret.is_some();
                match how {
                    How::Call(func) | How::Held(_, _, func) if !gives(func) => {
                        let mut new = does(how, None, &all, from, None)?;
                        let value = Const::Undefined;
                        new.insts.push(Inst::Const { dst, value });
                        return Some(checked(new));
                    }
                    _ => return does(how, Some(dst), &all, from, Some(None)).map(checked),
                }
            }
            Inst::CallIface {
                dst,
                iface,
                method: number,
                ref args,
            } => {
                let meta = prog.ifaces[iface as usize].methods.get(number as usize)?;
                let of = self.sets.get(at(args[0]));
                // (The `length` of arrays.)
                if meta.name == "get#length"
                    && !of.is_empty()
                    && of.iter().all(|o| matches!(o, Origin::Array(_)))
                {
                    let dst = dst.filter(|&d| ty(d) == MTy::F64)?;
                    let mut new = New::default();
                    let len = new.var(MTy::I32);
                    new.insts.push(Inst::ArrayLen {
                        dst: len,
                        array: args[0],
                    });
                    new.insts.push(Inst::Convert {
                        dst,
                        op: ConvOp::I32ToF64,
                        src: len,
                    });
                    return Some(new);
                }
                let by_name = std::cell::Cell::new(false);
                let passes = std::cell::Cell::new(false);
                let (how, cast) = one(at(args[0]), &|o| {
                    let builtin = prog.classes.len() as u32;
                    let row = match o {
                        Origin::Class(k) => k,
                        Origin::Str => builtin + STR_ROW,
                        Origin::Array(t) => builtin + BUILTIN_ROWS + t,
                        _ => return None,
                    };
                    if let Some(&t) = self.itables.get(&(row, iface)) {
                        let m = prog.itables[t].methods.get(number as usize)?;
                        return Some((self.how(m.0), None));
                    }
                    let Origin::Class(k) = o else { return None };
                    by_name.set(meta.classes.is_none());
                    if let Some(name) = meta.name.strip_prefix("get#") {
                        let classes = meta.classes.as_deref();
                        return named(k, name, meta.ret.as_ref()?, classes, meta.adapter);
                    }
                    if meta.rest || meta.name.starts_with("set#") {
                        return None;
                    }
                    passes.set(true);
                    let (how, ret) = method(k, &meta.name)?;
                    let to = match &meta.ret {
                        Some(to) => cast(ret, to)?,
                        None => None,
                    };
                    Some((how, to))
                })?;
                let to = (by_name.get() && meta.ret.is_some()).then_some(cast);
                let from = |i: usize| meta.params.get(i).copied().unwrap_or(DynRet::Void);
                let from: Passes = passes.get().then_some(&from);
                return does(how, dst, args, from, to);
            }
            Inst::CallVirtual {
                dst,
                slot,
                ref args,
            } => {
                let how = self.same(at(args[0]), |o| {
                    let Origin::Class(k) = o else { return None };
                    let m = prog.classes[k as usize].vtable.get(slot as usize)?;
                    Some(self.how(m.0))
                })?;
                return doing(how, dst, args, None);
            }
            Inst::CallClosure { dst, ref args } => {
                let func = self.same(at(args[0]), |o| match o {
                    Origin::Func(func) => self.same_code.get(func as usize).copied(),
                    _ => None,
                })?;
                call(dst, func, args)?
            }
            // (Only what no value passes: `null` and `undefined`, which any
            // variable may hold, do not pass either.)
            Inst::TypeTest { dst, src, test } if ty(src).is_ref() => {
                let is = self.all(at(src), |o| self.is.passes(o, test))?;
                // (`typeof null` is "object".)
                let null = is || test == TypeTest::TypeOf(TypeOfTag::Object);
                if null && !f.is_non_null(src) {
                    return None;
                }
                Inst::Const {
                    dst,
                    value: Const::Bool(is),
                }
            }
            Inst::InstanceOf { dst, object, class } => {
                let is = self.all(at(object), |o| self.is.passes(o, TypeTest::Class(class)))?;
                if is && !f.is_non_null(object) {
                    return None;
                }
                Inst::Const {
                    dst,
                    value: Const::Bool(is),
                }
            }
            Inst::CheckedCast { dst, src, target } if ty(dst).is_ref() => {
                let (to, nullish) = inner_cast(prog.casts.get(target as usize)?);
                if !nullish && !f.is_non_null(src)
                    || !self.sets.get(at(src)).iter().all(|&o| self.is.keeps(o, to))
                {
                    return None;
                }
                Inst::Copy { dst, src }
            }
            // (Values that are all of the one primitive.)
            Inst::CheckedCast { dst, src, target }
                if match prog.casts.get(target as usize) {
                    Some(&CastTarget::Prim(p @ (PrimKind::Bool | PrimKind::F64))) => {
                        self.sets.get(at(src)).iter().all(|&o| o == boxed(p))
                    }
                    _ => false,
                } =>
            {
                Inst::UnboxPrim { dst, src }
            }
            _ => return None,
        };
        Some(new.into())
    }
}

/// The fields of the program's classes: a class's and the same ones of its
/// subclasses count as one, and those of the instances of a generic class.
struct Families {
    /// By class, the offsets and numbers of its fields.
    of: Vec<Vec<(u32, u32)>>,
    /// By field, the classes that have it.
    members: Vec<Vec<u32>>,
}

impl Families {
    fn new(prog: &Program) -> Self {
        let mut numbers: HashMap<(u32, &str, &str), u32> = HashMap::default();
        let mut members: Vec<Vec<u32>> = Vec::new();
        let field = |k: u32, offset: u32| {
            let class = &prog.classes[k as usize];
            let i = class.fields.iter().position(|f| f.0 == offset)?;
            Some(class.field_names[i].as_str())
        };
        let mut of = Vec::with_capacity(prog.classes.len());
        for (k, class) in prog.classes.iter().enumerate() {
            let mut fields = Vec::with_capacity(class.fields.len());
            for ((offset, _), name) in class.fields.iter().zip(&class.field_names) {
                let mut at = k as u32;
                while let Some(p) = prog.classes[at as usize].parent {
                    if field(p, *offset) != Some(name) {
                        break;
                    }
                    at = p;
                }
                let first = &prog.classes[at as usize];
                let owner = match first.kind {
                    ClassKind::ObjectLiteral => "",
                    _ => first.name.split('<').next().unwrap_or_default(),
                };
                let n = *numbers.entry((*offset, name, owner)).or_insert_with(|| {
                    members.push(Vec::new());
                    members.len() as u32 - 1
                });
                members[n as usize].push(k as u32);
                fields.push((*offset, n));
            }
            of.push(fields);
        }
        Self { of, members }
    }

    fn get(&self, class: u32, offset: u32) -> Option<u32> {
        let fields = self.of.get(class as usize)?;
        fields.iter().find(|f| f.0 == offset).map(|f| f.1)
    }
}

/// The type tests origins pass.
struct Is<'p> {
    prog: &'p Program,
    /// By class, those whose objects are instances of it.
    instances: Vec<Vec<u32>>,
    /// The classes and interfaces that have an itable.
    itables: HashSet<(u32, u32)>,
}

impl Is<'_> {
    /// Whether class `k` is one of the program's or an object literal's.
    fn plain(&self, k: u32) -> bool {
        matches!(
            self.prog.classes[k as usize].kind,
            ClassKind::Plain | ClassKind::ObjectLiteral
        )
    }

    /// What `typeof` gives for values of origin `o`, among these tags.
    fn type_of(&self, o: Origin) -> Option<Option<TypeOfTag>> {
        Some(match o {
            Origin::Any(_) | Origin::Box(_) => return None,
            Origin::Str | Origin::Num | Origin::Int | Origin::Bool => None,
            Origin::Array(_) => Some(TypeOfTag::Object),
            Origin::Func(_) => Some(TypeOfTag::Function),
            Origin::Class(k) => {
                let class = &self.prog.classes[k as usize];
                // (A function with properties: its function is `#call`.)
                let called = || class.field_names.iter().any(|n| n == "#call");
                Some(match class.kind {
                    ClassKind::ClassValue => TypeOfTag::Function,
                    ClassKind::BigInt => TypeOfTag::BigInt,
                    ClassKind::Symbol => TypeOfTag::Symbol,
                    _ if called() => TypeOfTag::Function,
                    _ => TypeOfTag::Object,
                })
            }
        })
    }

    /// Whether values of origin `o` pass `test`, when all do or none.
    fn passes(&self, o: Origin, test: TypeTest) -> Option<bool> {
        let leaf = matches!(o, Origin::Str | Origin::Num | Origin::Int | Origin::Bool);
        if let TypeTest::TypeOf(t) = test {
            return self.type_of(o).map(|of| of == Some(t));
        }
        match o {
            Origin::Any(_) | Origin::Box(_) => return None,
            Origin::Class(k) if !self.plain(k) && !matches!(test, TypeTest::Class(_)) => {
                return None;
            }
            _ => {}
        }
        Some(match test {
            TypeTest::Str => o == Origin::Str,
            TypeTest::Number => matches!(o, Origin::Num | Origin::Int),
            TypeTest::Prim(p) if boxed(p) == Origin::Int && o == Origin::Int => return None,
            TypeTest::Prim(p) => o == boxed(p),
            TypeTest::Array => matches!(o, Origin::Array(_)),
            TypeTest::RefArray if matches!(o, Origin::Array(_)) => return None,
            TypeTest::RefArray => false,
            TypeTest::Function => matches!(o, Origin::Func(_)),
            TypeTest::Class(of) => match o {
                Origin::Class(k) => self.instances.get(of as usize)?.binary_search(&k).is_ok(),
                Origin::Array(_) => return None,
                _ => false,
            },
            TypeTest::FnType(t) => match o {
                Origin::Func(f) => self.prog.funcs[f as usize].dyn_sig.types.contains(&t),
                _ => false,
            },
            TypeTest::Object => !leaf && !matches!(o, Origin::Array(_) | Origin::Func(_)),
            // (`null` and `undefined` are in no set, and `typeof null` is
            // "object".)
            TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish => return None,
            TypeTest::Iface(i) => match o {
                Origin::Class(k) => self.itables.contains(&(k, i)),
                Origin::Str | Origin::Array(_) => return None,
                _ => false,
            },
            TypeTest::TypeOf(_) => return None,
        })
    }

    /// Whether a cast to `to` gives every value of origin `o` (none is
    /// `null` or `undefined`) as it is.
    fn keeps(&self, o: Origin, to: &CastTarget) -> bool {
        if self.cast(o, to) != (true, false) {
            // (An array of references as `any[]`.)
            let array = |t: u32| &self.prog.array_types[t as usize];
            return match (o, to) {
                (Origin::Array(t), CastTarget::Array(None)) => array(t).elem.is_ref(),
                (Origin::Array(t), CastTarget::Array(Some(to))) => match prim_of(array(t).elem) {
                    Some(p) => **to == CastTarget::Prim(p),
                    // (What the type of its elements says they are.)
                    None => (array(t).check)
                        .and_then(|i| self.prog.casts.get(i as usize))
                        .is_some_and(|of| of == &**to || fits(of, to)),
                },
                _ => false,
            };
        }
        match to {
            CastTarget::Rec(i) => self.keeps(o, &self.prog.casts[*i as usize]),
            CastTarget::OrNullish { inner, .. } => self.keeps(o, inner),
            // (The first that takes it.)
            CastTarget::Union(ts) => (ts.iter())
                .find(|t| self.cast(o, t) != (false, false))
                .is_some_and(|t| self.keeps(o, t)),
            CastTarget::Str | CastTarget::Func { .. } => true,
            CastTarget::Class(c) => self.passes(o, TypeTest::Class(*c)) == Some(true),
            CastTarget::Iface(..) => matches!(o, Origin::Class(_)),
            // (A boxed value of this kind, when it stays boxed.)
            CastTarget::Prim(p) => o != Origin::Int && o == boxed(*p),
            _ => false,
        }
    }

    /// Whether a place of type `ty` may hold values of origin `o`.
    fn held(&self, o: Origin, ty: &CastTarget) -> bool {
        match ty {
            CastTarget::OrNullish { inner, .. } => self.held(o, inner),
            CastTarget::Union(ts) => ts.iter().any(|t| self.held(o, t)),
            // (Whatever its parameters: calls pass what it takes.)
            CastTarget::Func { .. } => !matches!(
                o,
                Origin::Str | Origin::Num | Origin::Int | Origin::Bool | Origin::Array(_)
            ),
            _ => self.cast(o, ty) != (false, false),
        }
    }

    /// What a cast to `to` can make of values of origin `o`: whether it may
    /// give the value itself, and a new one made of what is in it. (Neither:
    /// it fails.)
    fn cast(&self, o: Origin, to: &CastTarget) -> (bool, bool) {
        const SAME: (bool, bool) = (true, false);
        const MADE: (bool, bool) = (false, true);
        const ANY: (bool, bool) = (true, true);
        const FAILS: (bool, bool) = (false, false);
        let class = match o {
            Origin::Any(_) | Origin::Box(_) => return ANY,
            Origin::Class(k) => Some(k),
            _ => None,
        };
        let when = |b: bool| if b { SAME } else { FAILS };
        match to {
            CastTarget::Rec(i) => match self.prog.casts.get(*i as usize) {
                Some(CastTarget::Rec(_)) | None => ANY,
                Some(to) => self.cast(o, to),
            },
            CastTarget::OrNullish { inner, .. } => self.cast(o, inner),
            CastTarget::Union(ts) => ts.iter().fold(FAILS, |a, t| {
                let b = self.cast(o, t);
                (a.0 || b.0, a.1 || b.1)
            }),
            CastTarget::Null | CastTarget::Undefined => FAILS,
            // (Boxed: as another kind of number, a new one.)
            CastTarget::Prim(p) => match (o, boxed(*p)) {
                (Origin::Int, Origin::Int) => ANY,
                (Origin::Num | Origin::Int, Origin::Num | Origin::Int) if o != boxed(*p) => MADE,
                (o, to) => when(o == to),
            },
            CastTarget::Str | CastTarget::StrIn(_) => when(o == Origin::Str),
            CastTarget::Class(c) => match class {
                Some(_) => when(self.passes(o, TypeTest::Class(*c)) != Some(false)),
                None => FAILS,
            },
            CastTarget::Tuple { class: c, .. } => match (class, o) {
                (Some(_), _) => when(self.passes(o, TypeTest::Class(*c)) != Some(false)),
                (_, Origin::Array(_)) => MADE,
                _ => FAILS,
            },
            CastTarget::Array(_) => match (class, o) {
                (Some(k), _) if !self.plain(k) => ANY,
                (_, Origin::Array(_)) => ANY,
                _ => FAILS,
            },
            CastTarget::Dict(_) => match class {
                Some(k) if self.plain(k) => MADE,
                Some(_) => ANY,
                None => FAILS,
            },
            CastTarget::Iface(i, _) => match class {
                Some(k) => {
                    let open = self.prog.ifaces.get(*i as usize).is_none_or(|m| m.open);
                    when(open || self.itables.contains(&(k, *i)))
                }
                None => when(!matches!(o, Origin::Num | Origin::Int | Origin::Bool)),
            },
            CastTarget::Func { params, ret, .. } => match o {
                Origin::Func(f) => {
                    let f = &self.prog.funcs[f as usize];
                    let tys: Vec<_> = f.params.iter().map(|p| f.vars[p.0 as usize]).collect();
                    let fits = tys.len() <= params.len() + 1
                        && (tys.get(1..)).is_some_and(|t| *t == params[..tys.len() - 1])
                        && (ret.is_none() || f.ret == *ret);
                    when(fits)
                }
                _ => FAILS,
            },
        }
    }
}

/// The value `inst` tests and the test, if it is a type test: itself, or by
/// calling one of `tests`.
fn type_test(inst: &Inst, tests: &[Option<TypeTest>]) -> Option<(Var, TypeTest)> {
    match *inst {
        Inst::TypeTest { src, test, .. } => Some((src, test)),
        Inst::InstanceOf { object, class, .. } => Some((object, TypeTest::Class(class))),
        Inst::Call { func, ref args, .. } => match args[..] {
            [v] => Some((v, (*tests.get(func.0 as usize)?)?)),
            _ => None,
        },
        _ => None,
    }
}

/// See [`Flow::tests`].
fn tests(prog: &Program) -> Vec<Option<TypeTest>> {
    (prog.funcs.iter())
        .map(|f| {
            let block = straight(f)?;
            let [test] = &block.insts[..] else {
                return None;
            };
            let (v, is) = type_test(test, &[])?;
            (f.params == [v] && block.term == Terminator::Return(test.def())).then_some(is)
        })
        .collect()
}

/// What reading or calling a member of an object does.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// Reads the field at an offset.
    Field(u32, ElemKind),
    Call(u32),
    /// Calls the function the field at an offset holds, which is this one.
    Held(u32, ElemKind, u32),
    /// Calls this function with what the field at an offset holds.
    Adapted(u32, ElemKind, u32),
}

/// The instructions one becomes. They may use new variables, numbered down
/// from [`u32::MAX`], of the types `vars`.
#[derive(Default)]
struct New {
    insts: Vec<Inst>,
    vars: Vec<MTy>,
}

impl From<Inst> for New {
    fn from(inst: Inst) -> Self {
        Self {
            insts: vec![inst],
            vars: Vec::new(),
        }
    }
}

impl New {
    fn var(&mut self, ty: MTy) -> Var {
        self.vars.push(ty);
        Var(u32::MAX - (self.vars.len() as u32 - 1))
    }

    /// The instructions, the new variables among those of `f`.
    fn put(self, f: &mut Function) -> Vec<Inst> {
        let first = f.vars.len() as u32;
        if !f.non_null.is_empty() {
            f.non_null.resize(f.vars.len() + self.vars.len(), false);
        }
        f.vars.extend(self.vars);
        let name = |v: Var| match u32::MAX - v.0 {
            n if v.0 >= first => Var(first + n),
            _ => v,
        };
        (self.insts.iter())
            .map(|i| crate::inline::rename(i, name))
            .collect()
    }
}

/// A boxed value of primitive kind `p`.
fn boxed(p: PrimKind) -> Origin {
    match p {
        PrimKind::Bool => Origin::Bool,
        PrimKind::F64 => Origin::Num,
        PrimKind::F32 | PrimKind::I32 | PrimKind::I64 | PrimKind::U8 => Origin::Int,
    }
}

/// The type of variables of primitive kind `p`.
fn prim_type(p: PrimKind) -> MTy {
    match p {
        PrimKind::Bool => MTy::Bool,
        PrimKind::U8 | PrimKind::I32 => MTy::I32,
        PrimKind::I64 => MTy::I64,
        PrimKind::F32 => MTy::F32,
        PrimKind::F64 => MTy::F64,
    }
}

/// The check that throws as operation `inst` on an `any` value does when it
/// is `null` or `undefined`.
fn checks(inst: &Inst) -> Option<Inst> {
    let (src, op, key) = match *inst {
        Inst::DynGet { object, name, .. } => (object, NullOp::Read, NullKey::Name(name)),
        Inst::DynCall {
            callee,
            name: Some(name),
            ..
        } => (callee, NullOp::Read, NullKey::Name(name)),
        Inst::DynCall { callee, .. } => (callee, NullOp::Call, NullKey::None),
        _ => return None,
    };
    Some(Inst::CheckNonNull { src, op, key })
}

/// `to` without `null` and `undefined`, and whether it takes both.
fn inner_cast(to: &CastTarget) -> (&CastTarget, bool) {
    let (to, nullish) = match to {
        CastTarget::OrNullish {
            inner,
            null,
            undefined,
        } => {
            let prim = matches!(**inner, CastTarget::Prim(PrimKind::Bool | PrimKind::F64));
            (&**inner, prim || *null && *undefined)
        }
        _ => (to, false),
    };
    // (These take them for any type.)
    let any = matches!(
        to,
        CastTarget::Str
            | CastTarget::Class(_)
            | CastTarget::Tuple { .. }
            | CastTarget::Array(_)
            | CastTarget::Dict(_)
            | CastTarget::Iface(..)
    );
    (to, nullish || any)
}

/// Whether a cast to `to` gives every value of type `from`, one of strings,
/// as it is.
fn fits(from: &CastTarget, to: &CastTarget) -> bool {
    let nullish = |t: &CastTarget| match t {
        CastTarget::OrNullish {
            null, undefined, ..
        } => (*null, *undefined),
        _ => (false, false),
    };
    let ((null, undefined), takes) = (nullish(from), nullish(to));
    if null && !takes.0 || undefined && !takes.1 {
        return false;
    }
    match (element(from), element(to)) {
        (CastTarget::Str | CastTarget::StrIn(_), CastTarget::Str) => true,
        (CastTarget::StrIn(a), CastTarget::StrIn(b)) => a.iter().all(|s| b.contains(s)),
        _ => false,
    }
}

/// The kind of the numbers or booleans kept as `elem`.
fn prim_of(elem: ElemKind) -> Option<PrimKind> {
    Some(match elem {
        ElemKind::F64 => PrimKind::F64,
        ElemKind::F32 => PrimKind::F32,
        ElemKind::I32 => PrimKind::I32,
        ElemKind::I64 => PrimKind::I64,
        ElemKind::U8 => PrimKind::U8,
        ElemKind::Bool => PrimKind::Bool,
        ElemKind::Ref | ElemKind::NullableRef => return None,
    })
}

/// The code of a function without a branch.
fn straight(f: &Function) -> Option<&crate::Block> {
    let (first, rest) = f.blocks.split_first()?;
    // (What follows a `return`.)
    let dead = |b: &crate::Block| b.insts.is_empty() && b.term == Terminator::Unreachable;
    (matches!(first.term, Terminator::Return(_))
        && first.handler.is_none()
        && rest.iter().all(dead))
    .then_some(first)
}

/// By function, the field of its first argument it gives, when that is all
/// it does.
fn gets(prog: &Program) -> Vec<Option<(u32, ElemKind)>> {
    (prog.funcs.iter())
        .map(|f| match (&straight(f)?.insts[..], &straight(f)?.term) {
            (
                [Inst::FieldGet {
                    dst,
                    object,
                    offset,
                    elem,
                    ..
                }],
                Terminator::Return(Some(v)),
            ) if v == dst && f.params.first() == Some(object) => Some((*offset, *elem)),
            _ => None,
        })
        .collect()
}

/// Undoes [`Flow::narrow`].
fn widen(vars: &mut [Set], whole: Vec<(Var, Set)>) {
    for (v, s) in whole.into_iter().rev() {
        vars[v.0 as usize] = s;
    }
}

/// In a block, a type test told that a variable passes it, or fails it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Narrow {
    var: Var,
    test: TypeTest,
    passes: bool,
}

/// What type tests say in each block of `f`: those of the branches that
/// lead there, and only there, of variables assigned once.
fn narrowings(f: &Function, tests: &[Option<TypeTest>]) -> Vec<Vec<Narrow>> {
    let mut out: Vec<Vec<Narrow>> = vec![Vec::new(); f.blocks.len()];
    if !(f.blocks.iter().flat_map(|b| &b.insts)).any(|i| type_test(i, tests).is_some()) {
        return out;
    }
    let mut defs = vec![0u32; f.vars.len()];
    let mut def_block: Vec<Option<usize>> = vec![None; f.vars.len()];
    f.params.iter().for_each(|p| defs[p.0 as usize] += 1);
    // By block, the only one that leads to it (`None`: several, or an
    // exception).
    let mut from: Vec<(u32, Option<usize>)> = vec![(0, None); f.blocks.len()];
    from[0].0 = 2;
    for (i, b) in f.blocks.iter().enumerate() {
        for d in b.insts.iter().filter_map(Inst::def) {
            defs[d.0 as usize] += 1;
            def_block[d.0 as usize] = Some(i);
        }
        if let Some((h, caught)) = b.handler {
            defs[caught.0 as usize] += 2;
            from[h.0 as usize].0 += 2;
        }
        let mut leads = |to: crate::BlockId| {
            let e = &mut from[to.0 as usize];
            *e = (e.0 + 1, Some(i));
        };
        match b.term {
            Terminator::Jump(to) => leads(to),
            Terminator::Branch { then, else_, .. } => {
                leads(then);
                leads(else_);
            }
            _ => {}
        }
    }
    let once = |v: Var| defs[v.0 as usize] == 1;
    // What the branch at the end of block `b` says when it is taken.
    let edge = |b: usize, to: usize, out: &mut Vec<Narrow>| {
        let block = &f.blocks[b];
        let Terminator::Branch { cond, then, else_ } = block.term else {
            return;
        };
        if then == else_ || !once(cond) {
            return;
        }
        let Some(mut at) = (block.insts.iter()).position(|i| i.def() == Some(cond)) else {
            return;
        };
        let Some((mut var, test)) = type_test(&block.insts[at], tests) else {
            return;
        };
        let passes = then.0 as usize == to;
        // (And of what it is a copy of, made in the same block.)
        loop {
            let assigned = |v: Var| block.insts[at..].iter().any(|i| i.def() == Some(v));
            if !once(var) || !f.vars[var.0 as usize].is_ref() || assigned(var) {
                return;
            }
            out.push(Narrow { var, test, passes });
            match (block.insts[..at].iter()).position(|i| i.def() == Some(var)) {
                Some(p) => match block.insts[p] {
                    Inst::Copy { src, .. } => (var, at) = (src, p),
                    _ => return,
                },
                None => return,
            }
        }
    };
    // (Up the blocks every way to a block goes through. What an edge says of
    // a variable holds after it when the variable was assigned before the
    // edge: another assignment only comes with another way through it.)
    let up = crate::cfg::idoms(f);
    let before = |d: usize, b: usize| {
        let mut at = Some(b);
        while at.is_some_and(|at| at != d) {
            at = at.and_then(|at| up[at]);
        }
        at.is_some()
    };
    let mut done = vec![false; f.blocks.len()];
    let mut chain = Vec::new();
    for i in 0..f.blocks.len() {
        let mut at = Some(i);
        while let Some(b) = at.filter(|&b| !done[b]) {
            chain.push(b);
            at = up[b];
        }
        while let Some(at) = chain.pop() {
            let mut says = Vec::new();
            if let (Some(_), (1, Some(b))) = (up[at], from[at]) {
                edge(b, at, &mut says);
                says.retain(|n| def_block[n.var.0 as usize].is_none_or(|d| before(d, b)));
            }
            if let Some(above) = up[at] {
                says.extend_from_slice(&out[above]);
            }
            out[at] = says;
            done[at] = true;
        }
    }
    out
}

/// By function, the first one that does the same: a small one of the same
/// place in the source (an instance of the same generic function), or that
/// only reads, converts and gives a field (what interfaces call to read
/// properties), whatever the class with the field there. The code compared is
/// what the analysis makes of it: two that call a function value they read
/// differ once each calls what it is for its objects.
fn same_code(prog: &Program, flow: &mut Flow) -> Vec<u32> {
    let mut first: HashMap<String, u32> = HashMap::default();
    (prog.funcs.iter().enumerate())
        .map(|(i, f)| {
            let i = i as u32;
            let Some(block) = straight(f) else { return i };
            if block.insts.len() > 8 {
                return i;
            }
            let reads = block.insts.iter().all(|i| {
                matches!(
                    i,
                    Inst::FieldGet { .. }
                        | Inst::Copy { .. }
                        | Inst::BoxPrim { .. }
                        | Inst::Const { .. }
                )
            });
            let (changes, cuts) = flow.resolve(i);
            if cuts.iter().any(|c| c.0 == 0) {
                return i;
            }
            let mut insts = block.insts.clone();
            let mut vars = Vec::new();
            for (_, k, new) in changes.into_iter().rev() {
                vars.push(new.vars);
                insts.splice(k as usize..=k as usize, new.insts);
            }
            for inst in &mut insts {
                if let Inst::FieldGet { class, .. } | Inst::FieldSet { class, .. } = inst {
                    *class = NO_CLASS;
                }
            }
            let place = if reads {
                None
            } else {
                // (An accessor's: any of the same name.)
                let name = f.name.rsplit('.').next().filter(|n| n.starts_with("get#"));
                Some((name.map_or(Some(f.source), |_| None), name, &block.locs))
            };
            let code = (
                &f.params,
                f.ret,
                (&f.vars, vars),
                &f.captures,
                insts,
                &block.term,
            );
            *first.entry(format!("{place:?} {code:?}")).or_insert(i)
        })
        .collect()
}

/// Whether the type tests `says` leave no value at all for a variable:
/// neither an object (see [`Flow::narrow`]) nor `null` or `undefined`.
fn impossible(vars: &[Set], says: &[Narrow]) -> bool {
    let said = |var, test| (says.iter()).any(|n| n.var == var && n.test == test && !n.passes);
    says.iter().any(|n| {
        vars[n.var.0 as usize] == Sets::EMPTY
            && match n.test {
                TypeTest::Null => !n.passes && said(n.var, TypeTest::Undefined),
                TypeTest::Undefined => false,
                TypeTest::Nullish => !n.passes,
                // (`typeof null` is "object".)
                TypeTest::TypeOf(TypeOfTag::Object) => false,
                _ => n.passes,
            }
    })
}

/// How many boxes `insts` make.
fn boxes(insts: &[Inst]) -> u32 {
    (insts.iter())
        .filter(|i| matches!(i, Inst::BoxNew { .. }))
        .count() as u32
}

/// Whether a variable of `f` is read before a definition of it, in the order
/// of the code.
fn reads_ahead(f: &Function) -> bool {
    let mut read = vec![false; f.vars.len()];
    f.blocks.iter().any(|b| {
        b.insts.iter().any(|inst| {
            inst.uses(|v| read[v.0 as usize] = true);
            (inst.def()).is_some_and(|d| f.vars[d.0 as usize].is_ref() && read[d.0 as usize])
        }) || {
            b.term.uses(|v| read[v.0 as usize] = true);
            false
        }
    })
}

/// The names of the fields, accessors and methods of `class`.
fn member_names(class: &crate::ClassLayout) -> HashSet<&str> {
    let fields = class.field_names.iter();
    (fields.map(|n| n.strip_suffix("#fn").unwrap_or(n)))
        .chain(class.methods.iter().map(|(n, _)| n.as_str()))
        .flat_map(|n| [Some(n), n.split_once('#').map(|(_, n)| n)])
        .flatten()
        .collect()
}

/// The properties every object has.
const OBJECT_MEMBERS: [&str; 7] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// The properties functions have.
const FUNCTION_MEMBERS: [&str; 8] = [
    "apply",
    "arguments",
    "bind",
    "call",
    "caller",
    "length",
    "name",
    "prototype",
];

/// The accessor of class `k` that reads property `name`.
fn named_getter(prog: &Program, k: u32, name: &str) -> Option<u32> {
    let class = &prog.classes[k as usize];
    let get = |m: &&(String, u32)| m.0.strip_prefix("get#") == Some(name);
    let (_, slot) = class.methods.iter().find(get)?;
    if class.field_names.iter().any(|n| n == name) {
        return None;
    }
    class.vtable.get(*slot as usize).map(|f| f.0)
}

/// Field `name` of class `k`, by offset and representation.
fn named_field(prog: &Program, k: u32, name: &str) -> Option<(u32, ElemKind)> {
    let class = &prog.classes[k as usize];
    let i = class.field_names.iter().position(|n| n == name)?;
    class.fields.get(i).copied()
}

/// The classes of the tuples a cast to `t` makes.
fn tuple_classes(t: &CastTarget, out: &mut Vec<u32>) {
    match t {
        CastTarget::OrNullish { inner, .. } => tuple_classes(inner, out),
        CastTarget::Array(e) | CastTarget::Dict(e) => {
            e.iter().for_each(|e| tuple_classes(e, out));
        }
        CastTarget::Union(ts) => ts.iter().for_each(|t| tuple_classes(t, out)),
        CastTarget::Tuple { class, elems } => {
            out.push(*class);
            elems.iter().flatten().for_each(|e| tuple_classes(e, out));
        }
        _ => {}
    }
}

/// What `t` is when it is not `null` or `undefined`.
fn element(t: &CastTarget) -> &CastTarget {
    match t {
        CastTarget::OrNullish { inner, .. } => element(inner),
        _ => t,
    }
}

/// By the type of their elements, the array types of the program.
fn arrays_of(prog: &Program) -> HashMap<String, Vec<u32>> {
    let mut of: HashMap<String, Vec<u32>> = HashMap::default();
    for (i, a) in prog.array_types.iter().enumerate() {
        if let Some(t) = a.check.and_then(|c| prog.casts.get(c as usize)) {
            of.entry(format!("{:?}", element(t)))
                .or_default()
                .push(i as u32);
        }
    }
    of
}

/// The types of the elements of the arrays that a cast to `t` leaves as they
/// are.
fn array_elements<'p>(prog: &'p Program, t: &'p CastTarget, out: &mut Vec<&'p CastTarget>) {
    match t {
        CastTarget::OrNullish { inner, .. } => array_elements(prog, inner, out),
        CastTarget::Array(Some(e)) => {
            out.push(e);
            array_elements(prog, e, out);
        }
        CastTarget::Dict(Some(e)) => array_elements(prog, e, out),
        CastTarget::Union(ts) => ts.iter().for_each(|t| array_elements(prog, t, out)),
        CastTarget::Tuple { elems, .. } => {
            (elems.iter().flatten()).for_each(|t| array_elements(prog, t, out));
        }
        // (One of a recursive type: its array's elements are again.)
        CastTarget::Rec(i) => {
            let of = prog.casts.get(*i as usize);
            if let Some(CastTarget::Array(Some(e)) | CastTarget::Dict(Some(e))) = of {
                if !out.iter().any(|o| std::ptr::eq(*o, &**e)) {
                    out.push(e);
                    array_elements(prog, e, out);
                }
            }
        }
        _ => {}
    }
}

/// What a function of the runtime library does with the references it
/// gets.
enum Keeps {
    /// Reads them only; the result, if a reference, is a string.
    Nothing,
    /// The same, with an array of strings as the result.
    Names,
    /// Anything.
    All,
}

fn intrinsic(op: Intrinsic) -> Keeps {
    use Intrinsic as I;
    match op {
        I::StrCharAt
        | I::StrCodePointAt
        | I::StrAt
        | I::StrIndexOf
        | I::StrLastIndexOf
        | I::StrIncludes
        | I::StrStartsWith
        | I::StrEndsWith
        | I::StrSlice
        | I::StrSubstring
        | I::StrUpper
        | I::StrLower
        | I::StrTrim
        | I::StrTrimStart
        | I::StrTrimEnd
        | I::StrPadStart
        | I::StrPadEnd
        | I::StrRepeat
        | I::StrReplace
        | I::StrReplaceAll
        | I::StrCompare
        | I::StrFromCharCode
        | I::StrFromCodePoint
        | I::NumToString
        | I::NumToFixed
        | I::ParseInt
        | I::ParseFloat
        | I::ConsoleLog
        | I::ConsoleError
        | I::HashNum
        | I::HashStr
        | I::HashRef
        | I::HashValue
        | I::DateNow
        | I::PerfNow
        | I::ArrayReserve
        | I::SetLength
        | I::RegexCompile
        | I::RegexReplace => Keeps::Nothing,
        I::BytesGetI8
        | I::BytesGetU8
        | I::BytesGetI16
        | I::BytesGetU16
        | I::BytesGetI32
        | I::BytesGetU32
        | I::BytesGetF32
        | I::BytesGetF64
        | I::BytesGetI64
        | I::BytesSet8
        | I::BytesSet16
        | I::BytesSet32
        | I::BytesSetF32
        | I::BytesSetF64
        | I::BytesSetI64
        | I::BytesElemIndex
        | I::BytesElemSlot => Keeps::Nothing,
        I::AnyKeys
        | I::OwnKeys
        | I::StrSplit
        | I::RegexExec
        | I::RegexExecParts
        | I::RegexNames => Keeps::Names,
        _ => Keeps::All,
    }
}

/// Prints, on stderr, why the operations of each kind that [`resolve_flows`]
/// leaves are decided at run time (`TSL_DYNAMIC`, see [`crate::census`]).
fn explain(
    prog: &Program,
    flow: &Flow,
    changes: &[(u32, u32, u32, New)],
    cuts: &HashMap<(u32, u32), u32>,
) {
    let changed: HashSet<_> = changes.iter().map(|c| (c.0, c.1, c.2)).collect();
    let mut kinds: HashMap<(&str, String), usize> = HashMap::default();
    for (i, (f, vars)) in prog.funcs.iter().zip(&flow.vars).enumerate() {
        let insts = (f.blocks.iter().enumerate())
            .flat_map(|(b, block)| block.insts.iter().enumerate().map(move |(k, i)| (b, k, i)));
        for (b, k, inst) in insts {
            let (func, b, k) = (i as u32, b as u32, k as u32);
            if changed.contains(&(func, b, k)) || cuts.get(&(func, b)).is_some_and(|end| k >= *end)
            {
                continue;
            }
            let (kind, on) = match inst {
                Inst::IfaceGet { object, .. } | Inst::IfaceSet { object, .. } => {
                    ("interface fields", *object)
                }
                Inst::CallIface { args, .. } => ("interface methods", args[0]),
                Inst::CallVirtual { args, .. } => ("virtual methods", args[0]),
                Inst::CallClosure { args, .. } => ("function values", args[0]),
                Inst::DynGet { object, .. } | Inst::DynIndex { object, .. } => {
                    ("properties of `any`", *object)
                }
                Inst::DynCall { callee, .. } => ("calls of `any`", *callee),
                // (What throws, by itself.)
                Inst::CheckedCast { .. }
                    if flow.throws(func, &f.blocks[b as usize], k as usize) =>
                {
                    continue;
                }
                Inst::CheckedCast { src, .. } => ("casts of `any`", *src),
                _ => continue,
            };
            let set = flow.sets.get(vars[on.0 as usize]);
            let sources: Vec<&str> = (Source::ALL.iter())
                .filter(|s| set.contains(&Origin::Any(s.0)))
                .map(|s| s.1)
                .collect();
            let why = match (&sources[..], &set[..]) {
                ([], []) => "no value gets there".to_string(),
                ([], [Origin::Class(k)]) if flow.may_have(*k, None) => {
                    "objects made by adding properties by name".to_string()
                }
                ([], [_]) => "one kind of value".to_string(),
                ([], all) => match all.len() {
                    n @ 2..=4 => format!("{n} kinds of values"),
                    _ => "5 or more kinds of values".to_string(),
                },
                _ => format!("unknown: {}", sources.join(", ")),
            };
            *kinds.entry((kind, why)).or_default() += 1;
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by(|a, b| (a.0 .0, b.1, &a.0 .1).cmp(&(b.0 .0, a.1, &b.0 .1)));
    for ((kind, why), n) in kinds {
        eprintln!("dynamic: flow: {n} {kind}: {why}");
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
        let (new, ends) = flow.resolve(f);
        changes.extend(new.into_iter().map(|(b, k, inst)| (f, b, k, inst)));
        cuts.extend(ends.into_iter().map(|(b, k)| ((f, b), k)));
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
        explain(prog, &flow, &changes, &cuts);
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
