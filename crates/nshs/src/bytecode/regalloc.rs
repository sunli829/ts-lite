//! Interpreter register allocation (M5.10).
//!
//! Compacts MIR virtual variables into a minimal set of interpreter registers
//! using exact liveness from `crate::mir::live::liveness` and
//! interference-graph coloring with copy coalescing (`Inst::Copy` instructions
//! whose endpoints do not interfere share a register and emit no `Op::Mov`).
//!
//! GC invariant: reference variables (`MTy::Str | MTy::Ref`) only ever share
//! registers with other reference variables, and non-reference variables only
//! share with non-reference variables, so `Function::ptr_regs` remains exact
//! at every safepoint.

use crate::{
    bytecode::Reg,
    mir::{
        self as mir,
        live::{liveness, Liveness},
        Inst,
    },
};

/// Register assignment for one function.
pub(crate) struct RegAlloc {
    /// MIR `Var(i)` -> interpreter `Reg`.
    pub map: Vec<Reg>,
    /// Total registers needed in the interpreter frame.
    pub n_regs: u32,
    /// Sorted list of registers that hold heap references (GC roots).
    pub ptr_regs: Vec<Reg>,
    /// Liveness computed during allocation (reused by codegen for dead-def
    /// skipping and compare-branch fusion).
    pub live: Liveness,
}

/// Allocates interpreter registers for `f`.
pub(crate) fn allocate(f: &mir::Function) -> RegAlloc {
    use crate::diagnostics::timing::{add, enabled, part};
    let n = f.vars.len();
    let lv = part("bytecode: regalloc: liveness", || liveness(f));
    let started = enabled().then(std::time::Instant::now);

    // Guard compile time on pathologically large generated functions.
    if n > 2048 {
        let map: Vec<Reg> = (0..n).map(|i| i as Reg).collect();
        let ptr_regs = f
            .vars
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_ref())
            .map(|(i, _)| i as Reg)
            .collect();
        return RegAlloc {
            map,
            n_regs: n as u32,
            ptr_regs,
            live: lv,
        };
    }

    let is_ref: Vec<bool> = f.vars.iter().map(|t| t.is_ref()).collect();
    let words = n.div_ceil(64);
    let mut interf = vec![0u64; n * words];
    let mut add_edge = |u: usize, v: usize| {
        if u != v {
            interf[u * words + v / 64] |= 1 << (v % 64);
            interf[v * words + u / 64] |= 1 << (u % 64);
        }
    };

    // Parameters `0..n_params` are pinned to registers `0..n_params` and all
    // mutually interfere (plus interfere with everything live on entry).
    let n_params = f.params.len();
    for i in 0..n_params {
        for j in (i + 1)..n_params {
            add_edge(i, j);
        }
        if !f.blocks.is_empty() {
            for v in lv.live_in.of(0).iter() {
                add_edge(i, v.0 as usize);
            }
        }
    }

    let mut copies: Vec<(usize, usize)> = Vec::new();
    for (bi, block) in f.blocks.iter().enumerate() {
        // Variables live together at the function's entry interfere. (Two
        // live together at another block's entry interfere where the later
        // of their last definitions on a path to it is: the other is live
        // after it, an edge added below, or in the handler's live set.)
        if bi == 0 {
            let entry_vars: Vec<usize> = lv.live_in.of(0).iter().map(|v| v.0 as usize).collect();
            for (k, &u) in entry_vars.iter().enumerate() {
                for &v in &entry_vars[k + 1..] {
                    add_edge(u, v);
                }
            }
        }

        let handler = lv.handler_live[bi].as_ref().map(|h| h.view());
        if let Some((_, catch_var)) = block.handler {
            if let Some(h) = handler {
                for v in h.iter() {
                    add_edge(catch_var.0 as usize, v.0 as usize);
                }
            }
        }

        let mut live = lv.live_out.of(bi).to_set();
        block.term.uses(|v| live.insert(v));
        for inst in block.insts.iter().rev() {
            if let Inst::Copy { dst, src } = *inst {
                if dst != src && is_ref[dst.0 as usize] == is_ref[src.0 as usize] {
                    copies.push((dst.0 as usize, src.0 as usize));
                }
                let d = dst.0 as usize;
                let s = src.0 as usize;
                for v in live.view().iter() {
                    if v.0 as usize != s {
                        add_edge(d, v.0 as usize);
                    }
                }
                if let Some(h) = handler {
                    for v in h.iter() {
                        if v.0 as usize != s {
                            add_edge(d, v.0 as usize);
                        }
                    }
                }
            } else if let Some(d_var) = inst.def() {
                let d = d_var.0 as usize;
                for v in live.view().iter() {
                    add_edge(d, v.0 as usize);
                }
                if let Some(h) = handler {
                    for v in h.iter() {
                        add_edge(d, v.0 as usize);
                    }
                }
            }
            if let Some(d_var) = inst.def() {
                live.remove(d_var);
            }
            inst.uses(|v| live.insert(v));
            if let Some(h) = handler {
                live.union(h);
            }
        }
    }

    if let Some(t) = started {
        add("bytecode: regalloc: interference", t.elapsed());
    }
    // Build move-preference adjacency list (only for non-interfering same-class
    // copies).
    let mut prefs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (a, b) in copies {
        if interf[a * words + b / 64] >> (b % 64) & 1 == 0 {
            prefs[a].push(b);
            prefs[b].push(a);
        }
    }

    // Greedy coloring with pinned params and copy-coalescing hints.
    let mut map: Vec<Option<Reg>> = vec![None; n];
    let mut reg_is_ref: Vec<bool> = Vec::new();
    for i in 0..n_params {
        map[i] = Some(i as Reg);
        reg_is_ref.push(is_ref[i]);
    }

    let mut used = Vec::new();
    for v in n_params..n {
        used.clear();
        for nb in crate::mir::live::bits(&interf[v * words..][..words]) {
            if let Some(r) = map[nb.0 as usize] {
                let r = r as usize;
                if r >= used.len() {
                    used.resize(r + 1, false);
                }
                used[r] = true;
            }
        }
        // Prefer an already-colored move partner's register if free and
        // matching class.
        let mut chosen = None;
        for &partner in &prefs[v] {
            if let Some(r) = map[partner] {
                let ru = r as usize;
                if reg_is_ref[ru] == is_ref[v] && (ru >= used.len() || !used[ru]) {
                    chosen = Some(r);
                    break;
                }
            }
        }
        // Otherwise pick the lowest available register of the same GC class.
        if chosen.is_none() {
            for (r, &r_ref) in reg_is_ref.iter().enumerate() {
                if r_ref == is_ref[v] && (r >= used.len() || !used[r]) {
                    chosen = Some(r as Reg);
                    break;
                }
            }
        }
        let r = match chosen {
            Some(r) => r,
            None => {
                let r = reg_is_ref.len() as Reg;
                reg_is_ref.push(is_ref[v]);
                r
            }
        };
        map[v] = Some(r);
    }

    let map: Vec<Reg> = map.into_iter().map(|r| r.expect("colored")).collect();
    let ptr_regs: Vec<Reg> = reg_is_ref
        .iter()
        .enumerate()
        .filter(|(_, &r)| r)
        .map(|(i, _)| i as Reg)
        .collect();
    RegAlloc {
        map,
        n_regs: reg_is_ref.len() as u32,
        ptr_regs,
        live: lv,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mir::{BinOp, Block, Const, MTy, Terminator, Var};

    #[test]
    fn compacts_and_preserves_gc_classes() {
        // Chain of 6 non-overlapping I32 temps + 2 non-overlapping Ref temps.
        let vars = vec![
            MTy::I32, // 0: param
            MTy::I32, // 1
            MTy::I32, // 2
            MTy::I32, // 3
            MTy::I32, // 4
            MTy::Ref, // 5
            MTy::Ref, // 6
        ];
        let f = mir::Function {
            non_null: Vec::new(),
            predicate: false,
            name: "f".into(),
            params: vec![Var(0)],
            ret: Some(MTy::I32),
            vars,
            blocks: vec![Block {
                insts: vec![
                    Inst::Copy {
                        dst: Var(1),
                        src: Var(0),
                    },
                    Inst::Const {
                        dst: Var(2),
                        value: Const::I32(1),
                    },
                    Inst::Binary {
                        dst: Var(3),
                        op: BinOp::Add,
                        ty: MTy::I32,
                        lhs: Var(1),
                        rhs: Var(2),
                    },
                    Inst::Copy {
                        dst: Var(4),
                        src: Var(3),
                    },
                    Inst::Const {
                        dst: Var(5),
                        value: Const::Null,
                    },
                    Inst::Copy {
                        dst: Var(6),
                        src: Var(5),
                    },
                ],
                term: Terminator::Return(Some(Var(4))),
                locs: Vec::new(),
                term_loc: mir::SourceLoc::NONE,
                handler: None,
            }],
            captures: None,
            dyn_sig: mir::DynSig {
                params: Vec::new(),
                ret: mir::DynRet::Void,
                rest: false,
                entry: None,
                types: Vec::new(),
                closure: Default::default(),
            },
            source: mir::SourceLoc::NONE,
        };
        let a = allocate(&f);
        assert!(a.n_regs < 7, "expected compaction, got {}", a.n_regs);
        // Ref vars must only map to ptr_regs; non-ref vars never to ptr_regs.
        for (i, t) in f.vars.iter().enumerate() {
            let r = a.map[i];
            assert_eq!(t.is_ref(), a.ptr_regs.contains(&r));
        }
        // Non-interfering copy `Var(4) = Var(3)` should coalesce.
        assert_eq!(a.map[3], a.map[4]);
    }
}
