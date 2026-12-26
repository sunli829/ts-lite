//! Sets of origins, each made once: two are the same when their numbers are.

use std::rc::Rc;

use tsl_diagnostics::map::HashMap;

use super::{Origin, Source};

/// A set of origins (an index into [`Sets`]).
pub(super) type Set = u32;

/// Every set made, each once.
pub(super) struct Sets {
    pub(super) sets: Vec<Rc<[Origin]>>,
    index: HashMap<Rc<[Origin]>, Set>,
    joins: HashMap<(Set, Set), Set>,
    /// The sets of one origin.
    ones: HashMap<Origin, Set>,
}

impl Sets {
    pub(super) const EMPTY: Set = 0;
    /// In place of the sets that got too large: unknown values, and whatever
    /// joins it is lost.
    pub(super) const FULL: Set = 1;
    /// Larger sets become [`Self::FULL`].
    pub(super) const MAX: usize = 512;

    pub(super) fn new() -> Self {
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

    pub(super) fn get(&self, s: Set) -> Rc<[Origin]> {
        self.sets[s as usize].clone()
    }

    pub(super) fn make(&mut self, of: Vec<Origin>) -> Set {
        let of: Rc<[Origin]> = of.into();
        if let Some(&s) = self.index.get(&of) {
            return s;
        }
        let s = self.sets.len() as Set;
        self.sets.push(of.clone());
        self.index.insert(of, s);
        s
    }

    pub(super) fn one(&mut self, o: Origin) -> Set {
        if let Some(&s) = self.ones.get(&o) {
            return s;
        }
        let s = self.make(vec![o]);
        self.ones.insert(o, s);
        s
    }

    pub(super) fn join(&mut self, a: Set, b: Set) -> Set {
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
    pub(super) fn any(&mut self, source: Source) -> Set {
        self.one(Origin::Any(source))
    }

    /// Whether `s` has unknown values.
    pub(super) fn unknown(&self, s: Set) -> bool {
        // (The first origins.)
        matches!(self.sets[s as usize].first(), Some(Origin::Any(_)))
    }
}
