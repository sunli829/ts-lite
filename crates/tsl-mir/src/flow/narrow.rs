//! What type tests say of variables in the blocks they lead to.

use super::{solve::straight, Set, Sets};
use crate::{Function, Inst, Program, Terminator, TypeOfTag, TypeTest, Var};

/// The value `inst` tests and the test, if it is a type test: itself, or by
/// calling one of `tests`.
pub(super) fn type_test(inst: &Inst, tests: &[Option<TypeTest>]) -> Option<(Var, TypeTest)> {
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
pub(super) fn tests(prog: &Program) -> Vec<Option<TypeTest>> {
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

/// In a block, a type test told that a variable passes it, or fails it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Narrow {
    pub(super) var: Var,
    pub(super) test: TypeTest,
    pub(super) passes: bool,
}

/// What type tests say in each block of `f`: those of the branches that
/// lead there, and only there, of variables assigned once.
pub(super) fn narrowings(f: &Function, tests: &[Option<TypeTest>]) -> Vec<Vec<Narrow>> {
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

/// Whether the type tests `says` leave no value at all for a variable:
/// neither an object (see [`Flow::narrow`]) nor `null` or `undefined`.
pub(super) fn impossible(vars: &[Set], says: &[Narrow]) -> bool {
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

/// Undoes [`Flow::narrow`].
pub(super) fn widen(vars: &mut [Set], whole: Vec<(Var, Set)>) {
    for (v, s) in whole.into_iter().rev() {
        vars[v.0 as usize] = s;
    }
}
