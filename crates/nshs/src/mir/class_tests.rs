//! Chains of class tests: blocks that test one object for a class each, one
//! after the other, as what dispatches the uses of a generic class's
//! instances does (`types/views.rs`). A program has a test for each instance
//! of the class, hundreds in a large one, so both the interpreter and native
//! code find the block to go on at by the object's class instead.

use std::collections::BTreeMap;

use crate::mir::{live::Liveness, Block, BlockId, Function, Inst, Terminator, TypeTest, Var};

/// Shorter chains stay as they are.
const LEAST: usize = 4;

/// A chain of class tests.
#[derive(Debug, PartialEq)]
pub struct ClassTests {
    /// The object tested.
    pub src: Var,
    /// The classes, in the order tested, and where the program goes on when
    /// the object is of one.
    pub cases: Vec<(u32, BlockId)>,
    /// Where it goes on when it is of none, or is `null` or `undefined`.
    pub other: BlockId,
}

impl ClassTests {
    /// Where an object of each class goes on, sorted by class: a class may
    /// be an instance of several tested, of which the first counts.
    /// `instances` tells those of a class ([`crate::mir::instances`]).
    pub fn targets<'a>(&self, instances: impl Fn(u32) -> &'a [u32]) -> Vec<(u32, BlockId)> {
        let mut out: BTreeMap<u32, BlockId> = BTreeMap::new();
        for &(class, target) in &self.cases {
            for &c in std::iter::once(&class).chain(instances(class)) {
                out.entry(c).or_insert(target);
            }
        }
        out.into_iter().collect()
    }
}

/// The chains of a function, by the block that starts each (where the last
/// instruction is the first test).
#[derive(Default)]
pub struct Chains {
    starts: BTreeMap<u32, ClassTests>,
    /// The blocks only reached from the one before them in a chain: nothing
    /// runs them.
    unused: Vec<u32>,
}

impl Chains {
    /// The chain that starts at the end of block `bi`.
    pub fn at(&self, bi: usize) -> Option<&ClassTests> {
        self.starts.get(&(bi as u32))
    }

    /// Whether nothing runs block `bi`.
    pub fn skips(&self, bi: usize) -> bool {
        self.unused.binary_search(&(bi as u32)).is_ok()
    }

    /// Finds the chains of `f`. `live`: its liveness, when known already.
    pub fn of(f: &Function, live: Option<&Liveness>) -> Self {
        let mut found = Self::default();
        let tests = f.blocks.iter().filter(|b| test(b).is_some()).count();
        if tests < LEAST {
            return found;
        }
        let own;
        let live = match live {
            Some(live) => live,
            None => {
                own = crate::mir::live::liveness(f);
                &own
            }
        };
        let mut entries = vec![0u32; f.blocks.len()];
        entries[0] += 1;
        for b in &f.blocks {
            b.term.successors().for_each(|t| entries[t] += 1);
            if let Some((h, _)) = b.handler {
                entries[h.0 as usize] += 1;
            }
        }
        let mut inner = vec![false; f.blocks.len()];
        for bi in 0..f.blocks.len() {
            if inner[bi] {
                continue;
            }
            // (The test of block `i`, if nothing else reads its result and
            // the program goes on after it in both cases: a loop counts its
            // rounds where it jumps back.)
            let step = |i: usize| {
                let (src, class, cond) = test(&f.blocks[i])?;
                let Terminator::Branch { then, else_, .. } = f.blocks[i].term else {
                    return None;
                };
                let forward = then.0 as usize > i && else_.0 as usize > i;
                let handler = live.handler_live[i].as_ref();
                let read = live.live_out.of(i).contains(cond)
                    || handler.is_some_and(|live| live.contains(cond));
                let object = f.vars[src.0 as usize].is_ref();
                (forward && object && !read).then_some((src, class, then, else_))
            };
            let Some((src, class, then, mut other)) = step(bi) else {
                continue;
            };
            let mut cases = vec![(class, then)];
            let mut blocks = Vec::new();
            while let Some((_, class, then, next)) = step(other.0 as usize).filter(|s| s.0 == src) {
                if f.blocks[other.0 as usize].insts.len() != 1 {
                    break;
                }
                cases.push((class, then));
                blocks.push(other.0);
                other = next;
            }
            if cases.len() < LEAST {
                continue;
            }
            // (Each only from the one before, which nothing runs either.)
            let alone = blocks.iter().take_while(|&&b| entries[b as usize] == 1);
            found.unused.extend(alone);
            blocks.iter().for_each(|&b| inner[b as usize] = true);
            found
                .starts
                .insert(bi as u32, ClassTests { src, cases, other });
        }
        found.unused.sort_unstable();
        found
    }
}

/// The class test block `b` ends with, as its branch's condition: the
/// object, the class and the condition.
fn test(b: &Block) -> Option<(Var, u32, Var)> {
    match (b.insts.last()?, &b.term) {
        (
            &Inst::TypeTest {
                dst,
                src,
                test: TypeTest::Class(class),
            },
            Terminator::Branch { cond, .. },
        ) if dst == *cond => Some((src, class, dst)),
        _ => None,
    }
}
