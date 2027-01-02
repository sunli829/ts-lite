//! Entering a function in the middle, at a loop (on-stack replacement):
//! the interpreter goes on in native code compiled from [`enter_at`].

use std::collections::HashMap;

use crate::mir::{Block, BlockId, Function, Inst, SourceLoc, Terminator, Var};

/// The rest of `f` from block `block` on, as a function whose parameters
/// are the variables `live` (all those live at the block's start).
pub fn enter_at(f: &Function, block: u32, live: &[Var]) -> Function {
    // The blocks reached from there; block 0 is the new entry.
    let mut places: HashMap<usize, u32> = HashMap::new();
    let mut order = vec![block as usize];
    places.insert(block as usize, 1);
    let mut i = 0;
    while let Some(&b) = order.get(i) {
        i += 1;
        let block = &f.blocks[b];
        let handler = block.handler.map(|(h, _)| h.0 as usize);
        for s in block.term.successors().chain(handler) {
            places.entry(s).or_insert_with(|| {
                order.push(s);
                order.len() as u32
            });
        }
    }

    // Constants made before the loop stay constants.
    let mut defs: HashMap<Var, Option<&Inst>> = f.params.iter().map(|p| (*p, None)).collect();
    for inst in f.blocks.iter().flat_map(|b| &b.insts) {
        if let Some(d) = inst.def() {
            let value = matches!(inst, Inst::Const { .. }).then_some(inst);
            defs.entry(d).and_modify(|e| *e = None).or_insert(value);
        }
    }

    let mut out = Function {
        name: f.name.clone(),
        params: (0..live.len() as u32).map(Var).collect(),
        ret: f.ret,
        vars: Vec::new(),
        blocks: Vec::with_capacity(order.len() + 1),
        captures: None,
        dyn_sig: f.dyn_sig.clone(),
        source: f.source,
        non_null: Vec::new(),
        predicate: false,
    };
    let mut vars: Vec<Option<Var>> = vec![None; f.vars.len()];
    let mut entry = Vec::new();
    let add = |out: &mut Function, v: Var| {
        let new = out.new_var(f.vars[v.0 as usize]);
        if f.is_non_null(v) {
            out.set_non_null(new);
        }
        new
    };
    for &v in live {
        let param = add(&mut out, v);
        vars[v.0 as usize] = Some(param);
    }
    for &v in live {
        if let Some(Some(inst)) = defs.get(&v) {
            let new = add(&mut out, v);
            let mut inst = (*inst).clone();
            *inst.def_mut().expect("a constant's variable") = new;
            entry.push(inst);
            vars[v.0 as usize] = Some(new);
        }
    }
    let mut map = |out: &mut Function, v: &mut Var| {
        *v = *vars[v.0 as usize].get_or_insert_with(|| add(out, *v));
    };
    out.blocks.push(Block {
        locs: vec![SourceLoc::NONE; entry.len()],
        insts: entry,
        term: Terminator::Jump(BlockId(1)),
        term_loc: SourceLoc::NONE,
        handler: None,
    });
    for &b in &order {
        let mut block = f.blocks[b].clone();
        for inst in &mut block.insts {
            if let Some(d) = inst.def_mut() {
                map(&mut out, d);
            }
            inst.uses_mut(|v| map(&mut out, v));
        }
        block.term.uses_mut(|v| map(&mut out, v));
        match &mut block.term {
            Terminator::Jump(t) => t.0 = places[&(t.0 as usize)],
            Terminator::Branch { then, else_, .. } => {
                then.0 = places[&(then.0 as usize)];
                else_.0 = places[&(else_.0 as usize)];
            }
            _ => {}
        }
        if let Some((h, v)) = &mut block.handler {
            h.0 = places[&(h.0 as usize)];
            map(&mut out, v);
        }
        out.blocks.push(block);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{BinOp, CmpOp, Const, DynRet, DynSig, MTy};

    #[test]
    fn enters_a_loop() {
        // 0: n = param; i = 0; step = 1 -> 1
        // 1: c = i < n; c ? 2 : 3
        // 2: i = i + step -> 1
        // 3: return i
        let (n, i, step, c) = (Var(0), Var(1), Var(2), Var(3));
        let block = |insts: Vec<Inst>, term| Block {
            locs: Vec::new(),
            insts,
            term,
            term_loc: SourceLoc::NONE,
            handler: None,
        };
        let int = |dst, v| Inst::Const {
            dst,
            value: Const::I32(v),
        };
        let f = Function {
            name: "f".into(),
            params: vec![n],
            ret: Some(MTy::I32),
            vars: vec![MTy::I32, MTy::I32, MTy::I32, MTy::Bool],
            blocks: vec![
                block(vec![int(i, 0), int(step, 1)], Terminator::Jump(BlockId(1))),
                block(
                    vec![Inst::Compare {
                        dst: c,
                        op: CmpOp::Lt,
                        ty: MTy::I32,
                        lhs: i,
                        rhs: n,
                    }],
                    Terminator::Branch {
                        cond: c,
                        then: BlockId(2),
                        else_: BlockId(3),
                    },
                ),
                block(
                    vec![Inst::Binary {
                        dst: i,
                        op: BinOp::Add,
                        ty: MTy::I32,
                        lhs: i,
                        rhs: step,
                    }],
                    Terminator::Jump(BlockId(1)),
                ),
                block(Vec::new(), Terminator::Return(Some(i))),
            ],
            captures: None,
            dyn_sig: DynSig {
                params: Vec::new(),
                ret: DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: SourceLoc::NONE,
            non_null: Vec::new(),
            predicate: false,
        };
        let out = enter_at(&f, 1, &[n, i, step]);
        assert_eq!(out.params, [Var(0), Var(1), Var(2)]);
        assert_eq!(out.blocks.len(), 4);
        // The step is a constant again.
        assert_eq!(out.blocks[0].insts, [int(Var(3), 1)]);
        let Terminator::Branch { then, else_, .. } = out.blocks[1].term else {
            panic!("the loop's head");
        };
        assert_eq!(
            out.blocks[then.0 as usize].insts,
            [Inst::Binary {
                dst: Var(1),
                op: BinOp::Add,
                ty: MTy::I32,
                lhs: Var(1),
                rhs: Var(3),
            }]
        );
        assert_eq!(
            out.blocks[else_.0 as usize].term,
            Terminator::Return(Some(Var(1)))
        );
    }
}
