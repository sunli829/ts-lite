//! Variable liveness (backward dataflow over the CFG).
//!
//! Native code uses it to clear the GC root slots of reference variables
//! once they are dead, so that the collector does not keep their objects
//! alive (design doc 6.2).

use crate::{Block, Function, Var};

/// A set of variables of one function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarSet(Vec<u64>);

impl VarSet {
    pub fn new(n: usize) -> Self {
        Self(vec![0; n.div_ceil(64)])
    }

    pub fn contains(&self, v: Var) -> bool {
        let i = v.0 as usize;
        self.0[i / 64] >> (i % 64) & 1 != 0
    }

    pub fn insert(&mut self, v: Var) {
        let i = v.0 as usize;
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub fn remove(&mut self, v: Var) {
        let i = v.0 as usize;
        self.0[i / 64] &= !(1 << (i % 64));
    }

    /// Adds the members of `other`; returns whether this set changed.
    pub fn union(&mut self, other: &VarSet) -> bool {
        let mut changed = false;
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            let n = *a | b;
            changed |= n != *a;
            *a = n;
        }
        changed
    }

    /// The members, in increasing order.
    pub fn iter(&self) -> impl Iterator<Item = Var> + '_ {
        bits(&self.0)
    }
}

/// The variables of a set given as bits, in increasing order.
pub fn bits(words: &[u64]) -> impl Iterator<Item = Var> + '_ {
    words.iter().enumerate().flat_map(|(w, &bits)| {
        let mut left = bits;
        std::iter::from_fn(move || {
            (left != 0).then(|| {
                let b = left.trailing_zeros();
                left &= left - 1;
                Var((w * 64) as u32 + b)
            })
        })
    })
}

/// Live variables at the start and end of each block.
#[derive(Debug, Clone)]
pub struct Liveness {
    pub live_in: Vec<VarSet>,
    pub live_out: Vec<VarSet>,
    /// For blocks with a handler: the variables the handler may read
    /// (live throughout the block, since any instruction may throw).
    pub handler_live: Vec<Option<VarSet>>,
}

/// Computes the liveness of `f`'s variables.
pub fn liveness(f: &Function) -> Liveness {
    let n = f.vars.len();
    let nb = f.blocks.len();
    let mut live_in = vec![VarSet::new(n); nb];
    let mut live_out = vec![VarSet::new(n); nb];
    // What each block reads before it writes it, and what it writes.
    let mut writes = vec![VarSet::new(n); nb];
    for (b, block) in f.blocks.iter().enumerate() {
        let (reads, writes) = (&mut live_in[b], &mut writes[b]);
        block.term.uses(|v| reads.insert(v));
        for inst in block.insts.iter().rev() {
            if let Some(d) = inst.def() {
                reads.remove(d);
                writes.insert(d);
            }
            inst.uses(|v| reads.insert(v));
        }
    }
    // (Blocks mostly come after those that jump to them: without a jump
    // back one round, the last block first, finds it all.)
    let again = crate::cfg::goes_back(f);
    let mut handler = VarSet::new(n);
    loop {
        let mut changed = false;
        for b in (0..nb).rev() {
            let block = &f.blocks[b];
            for s in block.term.successors() {
                live_out[b].union(&live_in[s]);
            }
            if let Some((h, catch)) = block.handler {
                handler.0.copy_from_slice(&live_in[h.0 as usize].0);
                handler.remove(catch);
                live_out[b].union(&handler);
                // (Any instruction may throw, before it writes too.)
                if !block.insts.is_empty() {
                    changed |= live_in[b].union(&handler);
                }
            }
            let out = live_out[b].0.iter().zip(&writes[b].0);
            for (x, (out, w)) in live_in[b].0.iter_mut().zip(out) {
                let new = *x | (out & !w);
                changed |= new != *x;
                *x = new;
            }
        }
        if !changed || !again {
            break;
        }
    }
    let handler_live = f
        .blocks
        .iter()
        .map(|b| handler_set(b, &live_in, n))
        .collect();
    Liveness {
        live_in,
        live_out,
        handler_live,
    }
}

/// The handler's live-in variables except the one receiving the error.
fn handler_set(block: &Block, live_in: &[VarSet], n: usize) -> Option<VarSet> {
    let (h, catch) = block.handler?;
    let mut s = VarSet::new(n);
    s.union(&live_in[h.0 as usize]);
    s.remove(catch);
    Some(s)
}

/// For each instruction of `block`, the variables live right after it.
pub fn live_after(block: &Block, live_out: &VarSet, handler: Option<&VarSet>) -> Vec<VarSet> {
    let mut live = live_out.clone();
    block.term.uses(|v| live.insert(v));
    let mut after = vec![live.clone(); block.insts.len()];
    for (i, inst) in block.insts.iter().enumerate().rev() {
        after[i] = live.clone();
        if let Some(d) = inst.def() {
            live.remove(d);
        }
        inst.uses(|v| live.insert(v));
        if let Some(h) = handler {
            live.union(h);
        }
    }
    after
}
