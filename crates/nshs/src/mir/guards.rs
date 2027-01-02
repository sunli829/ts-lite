//! What the type tests in a loop guard.
//!
//! The reads of a union's object behind a test of its type (`x instanceof
//! A`, `x.kind === "a"`, `typeof x !== "string"`) are of a class the object
//! has only when the test holds. In another object the bytes at that offset
//! are something else, so such a read must not run ahead of the test, which
//! moving it out of the loop ([`crate::mir::hoist_loop_invariants`]) does.
//!
//! [`Guards::allows`] says which reads may. A variable that does not change
//! in the loop has one type at the start of each round, the one it has before
//! the loop, until a test narrows it. So a read is safe when its block can be
//! reached from the header past no test that may narrow the object: the
//! checker found the read valid for that way too. Where both ways of a test
//! have met again, the type is the one before it. A read is also safe, behind
//! whatever test, when the object is known to be of the class: by the declared
//! type of the parameter or field it comes from, or by a read of that class
//! that is itself not behind a test.
//!
//! A test may narrow what it reads, what that was read from (`x` by
//! `x.kind`), and the other fields taken from the same object
//! (`const { kind, value } = x`). `<` and comparisons with a computed number
//! narrow nothing. What a function of result `x is T` looks at says nothing
//! about what it narrows: a test inlined from one may narrow anything.

use crate::{
    diagnostics::map::{HashMap, HashSet},
    mir::{
        cfg::{dominators, Preds},
        CastTarget, ClassLayout, CmpOp, DynParam, Function, Inst, MTy, SourceLoc, Terminator,
        TypeTest, Var, NO_CLASS,
    },
};

/// Where a value comes from: two variables with the same one hold the same
/// value in a loop that does not write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Origin {
    Var(Var),
    Global(u32),
    /// The field at the offset of the object that is the numbered origin.
    Field(u32, u32),
}

/// What the branch at the end of a block may narrow.
#[derive(Debug, Default)]
struct Test {
    /// Anything.
    any: bool,
    /// The origins of what it reads, and of what those are read from.
    reads: HashSet<u32>,
    /// It reads a parameter; a module variable. (Each may be one of several
    /// taken from one object.)
    param: bool,
    global: bool,
    /// What it only tests for `null` / `undefined`, which leaves the class.
    nullish: Option<u32>,
}

/// The types and classes of the program.
#[derive(Clone, Copy)]
pub(super) struct Types<'a> {
    pub(super) classes: &'a [ClassLayout],
    pub(super) casts: &'a [CastTarget],
    /// See [`in_predicates`](super::inline::in_predicates).
    pub(super) predicates: &'a [bool],
}

impl Types<'_> {
    /// Whether `loc` is in a function of result `x is T`, inlined.
    fn in_predicate(&self, loc: SourceLoc) -> bool {
        (loc.inlined_index()).is_some_and(|i| self.predicates.get(i) == Some(&true))
    }

    /// The class of the values of a declared type, when it is one class (or
    /// that and `null` / `undefined`).
    fn class_of(&self, declared: &DynParam) -> Option<u32> {
        let DynParam::Cast(i) = declared else {
            return None;
        };
        match self.casts.get(*i as usize)? {
            CastTarget::Class(c) => Some(*c),
            CastTarget::OrNullish { inner, .. } => match **inner {
                CastTarget::Class(c) => Some(c),
                _ => None,
            },
            _ => None,
        }
    }

    /// The class of the values of the field at `offset` of class `class`.
    fn class_of_field(&self, class: u32, offset: u32) -> Option<u32> {
        let class = self.classes.get(class as usize)?;
        let field = class.fields.iter().position(|f| f.0 == offset)?;
        self.class_of(class.field_casts.get(field)?)
    }

    /// Whether class `class` is `base` or extends it.
    fn extends(&self, class: u32, base: u32) -> bool {
        let parent = |c: &u32| self.classes.get(*c as usize)?.parent;
        std::iter::successors(Some(class), parent).any(|c| c == base)
    }
}

/// The type tests of one loop.
pub(super) struct Guards<'a> {
    types: Types<'a>,
    header: usize,
    /// Where the blocks lead, in the loop, and where the ways of a test meet.
    next: HashMap<usize, Vec<usize>>,
    tests: HashMap<usize, Test>,
    meets: HashMap<usize, usize>,
    /// The blocks reached past no test.
    open: HashSet<usize>,
    origins: HashMap<Origin, u32>,
    list: Vec<Origin>,
    /// The copies and field reads of the loop, by what they set.
    copies: HashMap<Var, Var>,
    reads: HashMap<Var, (Var, u32, u32)>,
    globals: HashMap<Var, u32>,
    params: HashSet<Var>,
    /// What is set in the functions of result `x is T` inlined in the loop.
    told: HashSet<Var>,
    /// By origin: the class of its declared type (`None`: reads of the field
    /// in several classes differ).
    declared: HashMap<u32, Option<u32>>,
    /// The origins read as an object of a class in `open` blocks (with the
    /// offset where the class is not known).
    seen: HashSet<(u32, u32, u32)>,
    /// By origin: the blocks reached past no test that may narrow it.
    valid: HashMap<u32, HashSet<usize>>,
}

impl<'a> Guards<'a> {
    /// Those of the loop with header `header` and blocks `body` (sorted).
    /// `defs`: how many times each variable is set in the function.
    pub(super) fn new(
        f: &Function,
        types: Types<'a>,
        header: usize,
        body: &[usize],
        defs: &[u32],
    ) -> Self {
        let mut of = Self {
            types,
            header,
            next: HashMap::default(),
            tests: HashMap::default(),
            meets: HashMap::default(),
            open: HashSet::default(),
            origins: HashMap::default(),
            list: Vec::new(),
            copies: HashMap::default(),
            reads: HashMap::default(),
            globals: HashMap::default(),
            params: HashSet::default(),
            told: HashSet::default(),
            declared: HashMap::default(),
            seen: HashSet::default(),
            valid: HashMap::default(),
        };
        let branches = |b: &&usize| matches!(f.blocks[**b].term, Terminator::Branch { .. });
        if !body.iter().any(|b| branches(&b)) {
            return of;
        }
        // What sets each variable of the loop that is set once.
        let mut set: HashMap<Var, &Inst> = HashMap::default();
        let mut inside: HashSet<Var> = HashSet::default();
        for &b in body {
            for (i, inst) in f.blocks[b].insts.iter().enumerate() {
                let Some(d) = inst.def() else { continue };
                inside.insert(d);
                if types.in_predicate(f.blocks[b].loc_at(i)) {
                    of.told.insert(d);
                }
                if defs.get(d.0 as usize) == Some(&1) {
                    set.insert(d, inst);
                }
            }
        }
        for (&d, inst) in &set {
            match **inst {
                // (Of a variable that keeps its value while the copy has it.)
                Inst::Copy { src, .. }
                    if !inside.contains(&src) || defs.get(src.0 as usize) == Some(&1) =>
                {
                    of.copies.insert(d, src);
                }
                Inst::FieldGet {
                    object,
                    offset,
                    class,
                    ..
                } => {
                    of.reads.insert(d, (object, offset, class));
                }
                Inst::GlobalGet { global, .. } => {
                    of.globals.insert(d, global);
                }
                _ => {}
            }
        }
        of.params = f.params.iter().copied().collect();
        let counters = of.counters(f, &set, body, defs);
        for &b in body.iter().filter(branches) {
            let Terminator::Branch { cond, .. } = f.blocks[b].term else {
                continue;
            };
            let mut test = Test {
                any: types.in_predicate(f.blocks[b].term_loc),
                ..Test::default()
            };
            of.test(&set, &inside, &counters, cond, &mut test);
            if test.any || !test.reads.is_empty() {
                of.tests.insert(b, test);
            }
        }
        if of.tests.is_empty() {
            return of;
        }
        for (i, &p) in f.params.iter().enumerate() {
            if let Some(c) = (f.dyn_sig.params.get(i)).and_then(|t| types.class_of(t)) {
                let origin = of.number(Origin::Var(p));
                of.declared.insert(origin, Some(c));
            }
        }
        // (All before the first question.)
        let reads: Vec<Var> = of.reads.keys().copied().collect();
        for v in reads {
            of.origin(v);
        }
        of.ways(f, body);
        of.open = of.reached(|_| false);
        for &b in body {
            if !of.open.contains(&b) {
                continue;
            }
            for inst in &f.blocks[b].insts {
                if let Inst::FieldGet {
                    object,
                    offset,
                    class,
                    ..
                }
                | Inst::FieldSet {
                    object,
                    offset,
                    class,
                    ..
                } = *inst
                {
                    let origin = of.origin(object);
                    of.seen.insert(seen(origin, offset, class));
                }
            }
        }
        of
    }

    /// Whether the read of `object` as one of class `class` at `offset`, in
    /// block `block` of the loop, may run before the loop. (Of what the read
    /// of `object` itself may, when that is in the loop.)
    pub(super) fn allows(&mut self, block: usize, object: Var, offset: u32, class: u32) -> bool {
        if self.tests.is_empty() || self.open.contains(&block) {
            return true;
        }
        let origin = self.origin(object);
        if self.seen.contains(&seen(origin, offset, class)) {
            return true;
        }
        let declared = self.declared.get(&origin).copied().flatten();
        if declared.is_some_and(|c| class != NO_CLASS && self.types.extends(c, class)) {
            return true;
        }
        if !self.valid.contains_key(&origin) {
            let blocks = self.reached(|t| !self.narrows(t, origin));
            self.valid.insert(origin, blocks);
        }
        self.valid[&origin].contains(&block)
    }

    /// Whether `test` may narrow `origin`.
    fn narrows(&self, test: &Test, origin: u32) -> bool {
        // (Whether it is there does not say of which class it is.)
        if test.nullish == Some(origin) {
            return false;
        }
        if test.any || test.reads.contains(&origin) {
            return true;
        }
        match self.list[origin as usize] {
            Origin::Var(v) => test.param && self.params.contains(&v),
            Origin::Global(_) => test.global,
            // (The fields of an object of one class do not say what the
            // others are. What a field may be read as changes with
            // that object, or with the one it is in.)
            Origin::Field(of, _) => {
                self.declared.get(&of).copied().flatten().is_none()
                    && (test.reads.contains(&of) || self.narrows(test, of))
            }
        }
    }

    /// The blocks that can be reached from the header past no test but those
    /// that `passes` holds for, and those after both ways of a test meet.
    fn reached(&self, passes: impl Fn(&Test) -> bool) -> HashSet<usize> {
        let mut out = HashSet::from_iter([self.header]);
        let mut work = vec![self.header];
        while let Some(b) = work.pop() {
            let to = match self.tests.get(&b) {
                Some(t) if !passes(t) => self.meets.get(&b).map(std::slice::from_ref),
                _ => self.next.get(&b).map(Vec::as_slice),
            };
            for &t in to.into_iter().flatten() {
                if out.insert(t) {
                    work.push(t);
                }
            }
        }
        out
    }

    /// Fills `next` and `meets`.
    fn ways(&mut self, f: &Function, body: &[usize]) {
        // The end of a round or of the loop is 0, then the blocks from the
        // last one on ([`dominators`] is fast in the order of the ways).
        let n = body.len() + 1;
        let place = |b: usize| match body.binary_search(&b) {
            Ok(i) if b != self.header => body.len() - i,
            _ => 0,
        };
        let mut edges = Vec::new();
        for (i, &b) in body.iter().enumerate() {
            let at = body.len() - i;
            let handler = f.blocks[b].handler.map(|(h, _)| h.0 as usize);
            let to: Vec<usize> = f.blocks[b].term.successors().chain(handler).collect();
            edges.extend(to.iter().map(|&t| (place(t), at)));
            if to.is_empty() {
                edges.push((0, at));
            }
            let to = to.into_iter().filter(|&t| place(t) != 0);
            self.next.insert(b, to.collect());
        }
        // (From the end back.)
        let back = Preds::new(n, edges.iter().copied());
        let from = Preds::new(n, edges.iter().map(|&(t, b)| (b, t)));
        let mut ends = vec![false; n];
        let mut work = vec![0];
        while let Some(t) = work.pop() {
            if !std::mem::replace(&mut ends[t], true) {
                work.extend(&from[t]);
            }
        }
        // (A way that never ends meets no other.)
        if ends.contains(&false) {
            return;
        }
        let after = dominators(n, &back);
        for (i, &b) in body.iter().enumerate() {
            if !self.tests.contains_key(&b) {
                continue;
            }
            let at = body.len() - i;
            // (The nearest: the others come after it.)
            let mut meet = None;
            for t in (1..n).filter(|&t| t != at && after.dominates(t, at)) {
                if meet.is_none_or(|m| after.dominates(m, t)) {
                    meet = Some(t);
                }
            }
            if let Some(m) = meet {
                self.meets.insert(b, body[body.len() - m]);
            }
        }
    }

    /// Adds to `test` what a branch on `v` may narrow.
    fn test(
        &mut self,
        set: &HashMap<Var, &Inst>,
        inside: &HashSet<Var>,
        counters: &HashSet<Var>,
        v: Var,
        test: &mut Test,
    ) {
        test.any |= self.is_told(v);
        let mut cond = self.copied(v);
        while let Some(Inst::Unary { src, .. }) = set.get(&cond) {
            test.any |= self.is_told(*src);
            cond = self.copied(*src);
        }
        if let Some(Inst::TypeTest {
            src,
            test: TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish,
            ..
        }) = set.get(&cond)
        {
            test.nullish = Some(self.origin(*src));
        }
        if test.any {
            return;
        }
        // (A variable with a number that changes: the checker narrows by
        // constants alone.)
        let computed = |v: Var| counters.contains(&v) || set.get(&v).is_some_and(|i| computes(i));
        let mut done: HashSet<Var> = HashSet::default();
        let mut work = vec![cond];
        while let Some(v) = work.pop() {
            let told = self.is_told(v);
            let v = self.copied(v);
            if told && v != cond {
                test.any = true;
                return;
            }
            if computed(v) || !done.insert(v) {
                continue;
            }
            let Some(inst) = set.get(&v) else {
                if self.params.contains(&v) && !inside.contains(&v) {
                    let origin = self.origin(v);
                    test.reads.insert(origin);
                    test.param = true;
                } else {
                    // Set more than once (`a ? b : c`), or before the loop:
                    // perhaps to what was taken from an object, to a test, or
                    // by a read that moved there, of which others may be.
                    test.any = true;
                }
                continue;
            };
            match **inst {
                Inst::Const { .. } => {}
                Inst::Compare { op, lhs, rhs, .. } => {
                    let equality = matches!(op, CmpOp::Eq | CmpOp::Ne);
                    let [lhs, rhs] = [lhs, rhs].map(|v| self.copied(v));
                    if equality && !computed(lhs) && !computed(rhs) {
                        work.extend([lhs, rhs]);
                    }
                }
                // (Of an element that changes from round to round.)
                Inst::ArrayGet { index, .. } if computed(self.copied(index)) => {}
                Inst::FieldGet { object, .. } => {
                    for v in [v, object] {
                        let origin = self.origin(v);
                        test.reads.insert(origin);
                    }
                    let object = self.copied(object);
                    // (One set more than once in the loop was taken from
                    // no other object.)
                    if set.contains_key(&object) || !inside.contains(&object) {
                        work.push(object);
                    }
                }
                Inst::GlobalGet { .. } => {
                    let origin = self.origin(v);
                    test.reads.insert(origin);
                    test.global = true;
                }
                _ => {
                    let origin = self.origin(v);
                    test.reads.insert(origin);
                    inst.uses(|v| work.push(v));
                }
            }
        }
    }

    /// The numbers set more than once that the loop sets, and only to
    /// computed ones. (Another may hold what was read from an
    /// object: `x?.kind`, or a `const` of a `finally` block, which is there
    /// twice.)
    fn counters<'i>(
        &self,
        f: &'i Function,
        set: &HashMap<Var, &'i Inst>,
        body: &[usize],
        defs: &[u32],
    ) -> HashSet<Var> {
        let number = |v: Var| {
            matches!(
                f.vars[v.0 as usize],
                MTy::I32 | MTy::I64 | MTy::F32 | MTy::F64
            )
        };
        let sets: Vec<(Var, &'i Inst)> = (body.iter().flat_map(|&b| &f.blocks[b].insts))
            .filter_map(|i| Some((i.def()?, i)))
            .filter(|(d, _)| number(*d) && defs.get(d.0 as usize) != Some(&1))
            .collect();
        let mut counters: HashSet<Var> = sets.iter().map(|s| s.0).collect();
        // (Those set to another, until it turns out to be none.)
        loop {
            let computed = |mut inst: &'i Inst| {
                for _ in 0..8 {
                    let (Inst::Copy { src, .. } | Inst::Convert { src, .. }) = inst else {
                        return computes(inst) || matches!(inst, Inst::Const { .. });
                    };
                    let src = self.copied(*src);
                    if counters.contains(&src) || (self.params.contains(&src) && number(src)) {
                        return true;
                    }
                    let Some(from) = set.get(&src) else {
                        return false;
                    };
                    inst = from;
                }
                false
            };
            let others: Vec<Var> = (sets.iter().filter(|s| !computed(s.1)))
                .map(|s| s.0)
                .filter(|v| counters.contains(v))
                .collect();
            if others.is_empty() {
                break;
            }
            for v in others {
                counters.remove(&v);
            }
        }
        counters
    }

    /// Whether `v`, or what it is a copy of, is in `told`.
    fn is_told(&self, mut v: Var) -> bool {
        if self.told.is_empty() {
            return false;
        }
        for _ in 0..=self.copies.len() {
            if self.told.contains(&v) {
                return true;
            }
            let Some(&src) = self.copies.get(&v) else {
                break;
            };
            v = src;
        }
        false
    }

    /// What `v` is a copy of, or `v`.
    fn copied(&self, mut v: Var) -> Var {
        // (Those of each other are of none.)
        for _ in 0..self.copies.len() {
            let Some(&src) = self.copies.get(&v) else {
                break;
            };
            v = src;
        }
        v
    }

    /// The number of the origin of `v`.
    fn origin(&mut self, v: Var) -> u32 {
        let v = self.copied(v);
        if let Some(&g) = self.globals.get(&v) {
            return self.number(Origin::Global(g));
        }
        let Some((object, offset, class)) = self.reads.remove(&v) else {
            return self.number(Origin::Var(v));
        };
        // (Away meanwhile: a variable set from itself ends here.)
        let of = self.origin(object);
        self.reads.insert(v, (object, offset, class));
        let origin = self.number(Origin::Field(of, offset));
        let class = self.types.class_of_field(class, offset);
        let declared = self.declared.entry(origin).or_insert(class);
        if *declared != class {
            *declared = None;
        }
        origin
    }

    fn number(&mut self, origin: Origin) -> u32 {
        *self.origins.entry(origin).or_insert_with(|| {
            self.list.push(origin);
            self.list.len() as u32 - 1
        })
    }
}

/// Whether `inst` computes a number.
fn computes(inst: &Inst) -> bool {
    matches!(
        inst,
        Inst::Binary { .. }
            | Inst::Math { .. }
            | Inst::StrLen { .. }
            | Inst::StrCodeUnit { .. }
            | Inst::StrCharLen { .. }
            | Inst::ToIndex { .. }
            | Inst::ArrayLen { .. }
    )
}

/// An entry of [`Guards::seen`].
fn seen(origin: u32, offset: u32, class: u32) -> (u32, u32, u32) {
    (origin, class, if class == NO_CLASS { offset } else { 0 })
}
