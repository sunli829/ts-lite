//! Variable liveness (backward dataflow over the CFG).
//!
//! Native code uses it to clear the GC root slots of reference variables
//! once they are dead, so that the collector does not keep their objects
//! alive (design doc 6.2).

use crate::{Block, Function, Inst, NullKey, Terminator, Var};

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

impl Inst {
    /// The variable this instruction writes, if any.
    pub fn def(&self) -> Option<Var> {
        use Inst::*;
        match self {
            Const { dst, .. }
            | Copy { dst, .. }
            | Unary { dst, .. }
            | Math { dst, .. }
            | Binary { dst, .. }
            | Compare { dst, .. }
            | Convert { dst, .. }
            | Concat { dst, .. }
            | GlobalGet { dst, .. }
            | StrLen { dst, .. }
            | StrIndex { dst, .. }
            | StrCodeUnit { dst, .. }
            | StrCodePointStr { dst, .. }
            | StrCharLen { dst, .. }
            | ToIndex { dst, .. }
            | ArrayNew { dst, .. }
            | ArrayLen { dst, .. }
            | ArrayGet { dst, .. }
            | ArrayPop { dst, .. }
            | NewObject { dst, .. }
            | FieldGet { dst, .. }
            | InstanceOf { dst, .. }
            | IfaceGet { dst, .. }
            | BoxNew { dst, .. }
            | BoxGet { dst, .. }
            | CaptureGet { dst, .. }
            | NewClosure { dst, .. }
            | BoxPrim { dst, .. }
            | UnboxPrim { dst, .. }
            | TypeTest { dst, .. }
            | TypeOf { dst, .. }
            | ValueEq { dst, .. }
            | CheckedCast { dst, .. }
            | DynGet { dst, .. }
            | DictNew { dst, .. }
            | DictGet { dst, .. }
            | DictDelete { dst, .. }
            | DictHas { dst, .. }
            | DictKeys { dst, .. }
            | DynCall { dst, .. }
            | DynIndex { dst, .. } => Some(*dst),
            Call { dst, .. }
            | CallHost { dst, .. }
            | Intrinsic { dst, .. }
            | ArrayPush { dst, .. }
            | CallVirtual { dst, .. }
            | CallIface { dst, .. }
            | CallClosure { dst, .. } => *dst,
            GlobalSet { .. }
            | ArraySet { .. }
            | FieldSet { .. }
            | IfaceSet { .. }
            | BoxSet { .. }
            | CaptureSet { .. }
            | CheckNonNull { .. }
            | ArrayTag { .. }
            | ArrayStoreCheck { .. }
            | DictSet { .. } => None,
        }
    }

    /// The variable this instruction writes, if any, for renaming it.
    pub fn def_mut(&mut self) -> Option<&mut Var> {
        use Inst::*;
        match self {
            Const { dst, .. }
            | Copy { dst, .. }
            | Unary { dst, .. }
            | Math { dst, .. }
            | Binary { dst, .. }
            | Compare { dst, .. }
            | Convert { dst, .. }
            | Concat { dst, .. }
            | GlobalGet { dst, .. }
            | StrLen { dst, .. }
            | StrIndex { dst, .. }
            | StrCodeUnit { dst, .. }
            | StrCodePointStr { dst, .. }
            | StrCharLen { dst, .. }
            | ToIndex { dst, .. }
            | ArrayNew { dst, .. }
            | ArrayLen { dst, .. }
            | ArrayGet { dst, .. }
            | ArrayPop { dst, .. }
            | NewObject { dst, .. }
            | FieldGet { dst, .. }
            | InstanceOf { dst, .. }
            | IfaceGet { dst, .. }
            | BoxNew { dst, .. }
            | BoxGet { dst, .. }
            | CaptureGet { dst, .. }
            | NewClosure { dst, .. }
            | BoxPrim { dst, .. }
            | UnboxPrim { dst, .. }
            | TypeTest { dst, .. }
            | TypeOf { dst, .. }
            | ValueEq { dst, .. }
            | CheckedCast { dst, .. }
            | DynGet { dst, .. }
            | DictNew { dst, .. }
            | DictGet { dst, .. }
            | DictDelete { dst, .. }
            | DictHas { dst, .. }
            | DictKeys { dst, .. }
            | DynCall { dst, .. }
            | DynIndex { dst, .. } => Some(dst),
            Call { dst, .. }
            | CallHost { dst, .. }
            | Intrinsic { dst, .. }
            | ArrayPush { dst, .. }
            | CallVirtual { dst, .. }
            | CallIface { dst, .. }
            | CallClosure { dst, .. } => dst.as_mut(),
            GlobalSet { .. }
            | ArraySet { .. }
            | FieldSet { .. }
            | IfaceSet { .. }
            | BoxSet { .. }
            | CaptureSet { .. }
            | CheckNonNull { .. }
            | ArrayTag { .. }
            | ArrayStoreCheck { .. }
            | DictSet { .. } => None,
        }
    }

    /// Calls `f` with each variable this instruction reads.
    pub fn uses(&self, mut f: impl FnMut(Var)) {
        use Inst::*;
        match self {
            Const { .. } | GlobalGet { .. } | NewObject { .. } | BoxNew { .. } => {}
            Math { a, b, .. } => {
                f(*a);
                f(*b);
            }
            Intrinsic { args, .. } => args.iter().for_each(|a| f(*a)),
            Copy { src, .. }
            | Unary { src, .. }
            | Convert { src, .. }
            | GlobalSet { src, .. }
            | ToIndex { src, .. }
            | BoxPrim { src, .. }
            | UnboxPrim { src, .. }
            | TypeTest { src, .. }
            | TypeOf { src, .. }
            | ArrayTag { array: src, .. }
            | CheckedCast { src, .. } => f(*src),
            CheckNonNull { src, key, .. } => {
                f(*src);
                if let NullKey::Index(i) = key {
                    f(*i);
                }
            }
            Binary { lhs, rhs, .. } | Compare { lhs, rhs, .. } | ValueEq { lhs, rhs, .. } => {
                f(*lhs);
                f(*rhs);
            }
            Concat { parts: vs, .. }
            | Call { args: vs, .. }
            | CallHost { args: vs, .. }
            | ArrayNew { items: vs, .. }
            | CallVirtual { args: vs, .. }
            | CallIface { args: vs, .. }
            | NewClosure { captures: vs, .. }
            | CallClosure { args: vs, .. }
            | DictNew { values: vs, .. } => vs.iter().for_each(|v| f(*v)),
            StrLen { string, .. } => f(*string),
            StrIndex { string, index, .. }
            | StrCodeUnit { string, index, .. }
            | StrCodePointStr { string, index, .. }
            | StrCharLen { string, index, .. } => {
                f(*string);
                f(*index);
            }
            ArrayLen { array, .. } | ArrayPop { array, .. } => f(*array),
            ArrayGet { array, index, .. } => {
                f(*array);
                f(*index);
            }
            ArraySet {
                array,
                index,
                value,
                ..
            }
            | ArrayStoreCheck {
                array,
                index,
                value,
                ..
            } => {
                f(*array);
                f(*index);
                f(*value);
            }
            ArrayPush { array, value, .. } => {
                f(*array);
                f(*value);
            }
            FieldGet { object, .. }
            | InstanceOf { object, .. }
            | IfaceGet { object, .. }
            | DynGet { object, .. } => f(*object),
            FieldSet { object, value, .. } | IfaceSet { object, value, .. } => {
                f(*object);
                f(*value);
            }
            BoxGet { boxed, .. } => f(*boxed),
            BoxSet { boxed, value } => {
                f(*boxed);
                f(*value);
            }
            CaptureGet { env, .. } => f(*env),
            CaptureSet { env, value, .. } => {
                f(*env);
                f(*value);
            }
            DictGet { dict, key, .. }
            | DictDelete { dict, key, .. }
            | DictHas { dict, key, .. } => {
                f(*dict);
                f(*key);
            }
            DictSet { dict, key, value } => {
                f(*dict);
                f(*key);
                f(*value);
            }
            DictKeys { dict, .. } => f(*dict),
            DynCall { callee, args, .. } => {
                f(*callee);
                args.iter().for_each(|v| f(*v));
            }
            DynIndex { object, index, .. } => {
                f(*object);
                f(*index);
            }
        }
    }

    /// Calls `f` with each variable this instruction reads, for renaming it.
    pub fn uses_mut(&mut self, mut f: impl FnMut(&mut Var)) {
        use Inst::*;
        match self {
            Const { .. } | GlobalGet { .. } | NewObject { .. } | BoxNew { .. } => {}
            Math { a, b, .. } => {
                f(a);
                f(b);
            }
            Intrinsic { args, .. } => args.iter_mut().for_each(f),
            Copy { src, .. }
            | Unary { src, .. }
            | Convert { src, .. }
            | GlobalSet { src, .. }
            | ToIndex { src, .. }
            | BoxPrim { src, .. }
            | UnboxPrim { src, .. }
            | TypeTest { src, .. }
            | TypeOf { src, .. }
            | ArrayTag { array: src, .. }
            | CheckedCast { src, .. } => f(src),
            CheckNonNull { src, key, .. } => {
                f(src);
                if let NullKey::Index(i) = key {
                    f(i);
                }
            }
            Binary { lhs, rhs, .. } | Compare { lhs, rhs, .. } | ValueEq { lhs, rhs, .. } => {
                f(lhs);
                f(rhs);
            }
            Concat { parts: vs, .. }
            | Call { args: vs, .. }
            | CallHost { args: vs, .. }
            | ArrayNew { items: vs, .. }
            | CallVirtual { args: vs, .. }
            | CallIface { args: vs, .. }
            | NewClosure { captures: vs, .. }
            | CallClosure { args: vs, .. }
            | DictNew { values: vs, .. } => vs.iter_mut().for_each(&mut f),
            StrLen { string, .. } => f(string),
            StrIndex { string, index, .. }
            | StrCodeUnit { string, index, .. }
            | StrCodePointStr { string, index, .. }
            | StrCharLen { string, index, .. } => {
                f(string);
                f(index);
            }
            ArrayLen { array, .. } | ArrayPop { array, .. } => f(array),
            ArrayGet { array, index, .. } => {
                f(array);
                f(index);
            }
            ArraySet {
                array,
                index,
                value,
                ..
            }
            | ArrayStoreCheck {
                array,
                index,
                value,
                ..
            } => {
                f(array);
                f(index);
                f(value);
            }
            ArrayPush { array, value, .. } => {
                f(array);
                f(value);
            }
            FieldGet { object, .. }
            | InstanceOf { object, .. }
            | IfaceGet { object, .. }
            | DynGet { object, .. } => f(object),
            FieldSet { object, value, .. } | IfaceSet { object, value, .. } => {
                f(object);
                f(value);
            }
            BoxGet { boxed, .. } => f(boxed),
            BoxSet { boxed, value } => {
                f(boxed);
                f(value);
            }
            CaptureGet { env, .. } => f(env),
            CaptureSet { env, value, .. } => {
                f(env);
                f(value);
            }
            DictGet { dict, key, .. }
            | DictDelete { dict, key, .. }
            | DictHas { dict, key, .. } => {
                f(dict);
                f(key);
            }
            DictSet { dict, key, value } => {
                f(dict);
                f(key);
                f(value);
            }
            DictKeys { dict, .. } => f(dict),
            DynCall { callee, args, .. } => {
                f(callee);
                args.iter_mut().for_each(&mut f);
            }
            DynIndex { object, index, .. } => {
                f(object);
                f(index);
            }
        }
    }
}

impl Terminator {
    /// Calls `f` with each variable the terminator reads.
    pub fn uses(&self, mut f: impl FnMut(Var)) {
        match self {
            Terminator::Branch { cond, .. } => f(*cond),
            Terminator::Return(Some(v)) | Terminator::Throw(v) => f(*v),
            Terminator::Jump(_) | Terminator::Return(None) | Terminator::Unreachable => {}
        }
    }

    /// Calls `f` with each variable the terminator reads, for renaming it.
    pub fn uses_mut(&mut self, mut f: impl FnMut(&mut Var)) {
        match self {
            Terminator::Branch { cond, .. } => f(cond),
            Terminator::Return(Some(v)) | Terminator::Throw(v) => f(v),
            Terminator::Jump(_) | Terminator::Return(None) | Terminator::Unreachable => {}
        }
    }

    /// The blocks control may continue in.
    pub fn successors(&self) -> impl Iterator<Item = usize> + use<> {
        let (a, b) = match self {
            Terminator::Jump(b) => (Some(b.0 as usize), None),
            Terminator::Branch { then, else_, .. } => {
                (Some(then.0 as usize), Some(else_.0 as usize))
            }
            _ => (None, None),
        };
        a.into_iter().chain(b)
    }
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
