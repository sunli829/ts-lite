//! Function-level versioning on integral parameters (design doc 1.3).
//!
//! A parameter that becomes a loop counter or an array index (`lo` in
//! `for (let i = lo; …) a[i]`) is an unknown `number`, so the integer
//! passes cannot treat values derived from it as integers. This pass gives
//! such functions a guarded copy: on entry, if every such parameter is an
//! `i32` integer (and not `-0`), it is reassigned from its `i32` value and
//! control enters the copy, where [`crate::integer_arithmetic`] knows its
//! range; otherwise control enters an unchanged copy of the function.
//!
//! Each such function also gets an integer version: a separate function
//! (same name, so stack traces do not change) whose parameters are `i32`.
//! A call whose arguments are known `i32` integers (a recursive call, or a
//! call with integer constants) calls it directly, without the guards
//! ([`crate::integer_arithmetic`] rewrites such calls).
//!
//! The choice depends only on data flow (a parameter reaching an integer
//! use inside a loop), never on names.

use tsl_diagnostics::map::{HashMap, HashSet};

use crate::{
    BinOp, Block, BlockId, CmpOp, Const, ConvOp, FuncId, Function, Inst, MTy, Program, Terminator,
    Var,
};

/// Functions larger than this (instructions) are not copied.
const MAX_FUNC_INSTS: usize = 800;

/// At most this many functions get integer versions.
const MAX_VERSIONED: usize = 200;

/// The integer version of a function: its id and the positions of the
/// parameters it takes as `i32`.
#[derive(Clone, Debug)]
pub struct IntVersion {
    pub func: FuncId,
    pub params: Vec<usize>,
}

/// Adds a guarded integer copy and an integer version to functions whose
/// parameters reach integer uses in loops (other than in `fallbacks`, the
/// fallback copies of loops [`crate::version_int_loops`] made integral, by
/// function). Returns the integer versions by function.
pub fn version_int_params(
    prog: &mut Program,
    fallbacks: &[HashSet<usize>],
) -> HashMap<FuncId, IntVersion> {
    let mut versions = HashMap::default();
    for fi in 0..prog.funcs.len() {
        if versions.len() >= MAX_VERSIONED {
            break;
        }
        let f = &prog.funcs[fi];
        if f.blocks.is_empty() {
            continue;
        }
        let size: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
        if size > MAX_FUNC_INSTS {
            continue;
        }
        let none = HashSet::default();
        let ps = candidates(f, fallbacks.get(fi).unwrap_or(&none));
        if ps.is_empty() {
            continue;
        }
        let int = int_version(f, &ps);
        let positions = ps
            .iter()
            .map(|p| f.params.iter().position(|q| q == p).unwrap())
            .collect();
        guard(&mut prog.funcs[fi], &ps);
        let id = FuncId(prog.funcs.len() as u32);
        prog.funcs.push(int);
        versions.insert(
            FuncId(fi as u32),
            IntVersion {
                func: id,
                params: positions,
            },
        );
    }
    versions
}

/// A copy of `f` taking parameters `ps` as `i32` (converted to `number`
/// on entry).
fn int_version(f: &Function, ps: &[Var]) -> Function {
    let mut g = f.clone();
    let mut as_f64: HashMap<Var, Var> = HashMap::default();
    for &p in ps {
        let v = new_var(&mut g, MTy::F64);
        g.vars[p.0 as usize] = MTy::I32;
        as_f64.insert(p, v);
    }
    let rename = |v: &mut Var| {
        if let Some(&n) = as_f64.get(v) {
            *v = n;
        }
    };
    for b in &mut g.blocks {
        for inst in &mut b.insts {
            if let Some(d) = inst.def_mut() {
                rename(d);
            }
            inst.uses_mut(rename);
        }
        b.term.uses_mut(rename);
    }
    // New entry: the conversions, then the old entry (moved to the end).
    let n = g.blocks.len();
    let old_entry = g.blocks[0].clone();
    g.blocks.push(old_entry);
    for block in &mut g.blocks[1..=n] {
        remap(block, &|t| if t == 0 { n } else { t });
    }
    let term_loc = g.blocks[0].term_loc;
    g.blocks[0] = Block {
        insts: ps
            .iter()
            .map(|&p| Inst::Convert {
                dst: as_f64[&p],
                op: ConvOp::I32ToF64,
                src: p,
            })
            .collect(),
        locs: Vec::new(),
        term: Terminator::Jump(BlockId(n as u32)),
        term_loc,
        handler: None,
    };
    g
}

/// Whether each block lies on a cycle (exception edges included).
fn in_loop(f: &Function) -> Vec<bool> {
    let succs = |b: usize| {
        let mut s: Vec<usize> = f.blocks[b].term.successors().collect();
        if let Some((h, _)) = f.blocks[b].handler {
            s.push(h.0 as usize);
        }
        s
    };
    (0..f.blocks.len())
        .map(|b| {
            let mut seen = vec![false; f.blocks.len()];
            let mut work = succs(b);
            while let Some(x) = work.pop() {
                if x == b {
                    return true;
                }
                if !seen[x] {
                    seen[x] = true;
                    work.extend(succs(x));
                }
            }
            false
        })
        .collect()
}

/// The `F64` parameters whose values (through copies and sums) reach an
/// integer use (`ToIndex`, `ToInt32`, `ToInt64`) inside a loop (not one of
/// the `skip` blocks).
fn candidates(f: &Function, skip: &HashSet<usize>) -> Vec<Var> {
    let loops = in_loop(f);
    let mut out = Vec::new();
    for &p in &f.params {
        if f.vars[p.0 as usize] != MTy::F64 {
            continue;
        }
        let mut set = HashSet::from_iter([p]);
        loop {
            let before = set.len();
            for inst in f.blocks.iter().flat_map(|b| &b.insts) {
                match *inst {
                    Inst::Copy { dst, src } if set.contains(&src) => {
                        if f.vars[dst.0 as usize] == MTy::F64 {
                            set.insert(dst);
                        }
                    }
                    Inst::Binary {
                        dst,
                        op: BinOp::Add | BinOp::Sub,
                        ty: MTy::F64,
                        lhs,
                        rhs,
                    } if set.contains(&lhs) || set.contains(&rhs) => {
                        set.insert(dst);
                    }
                    _ => {}
                }
            }
            if set.len() == before {
                break;
            }
        }
        let used = f.blocks.iter().enumerate().any(|(bi, b)| {
            loops[bi]
                && !skip.contains(&bi)
                && b.insts.iter().any(|inst| match *inst {
                    Inst::ToIndex { src, .. }
                    | Inst::Convert {
                        op: ConvOp::F64ToI32 | ConvOp::F64ToI64,
                        src,
                        ..
                    } => set.contains(&src),
                    _ => false,
                })
        });
        if used {
            out.push(p);
        }
    }
    out
}

fn new_var(f: &mut Function, ty: MTy) -> Var {
    f.vars.push(ty);
    Var(f.vars.len() as u32 - 1)
}

fn new_block(f: &mut Function, term_loc: crate::SourceLoc) -> usize {
    f.blocks.push(Block {
        insts: Vec::new(),
        locs: Vec::new(),
        term: Terminator::Unreachable,
        term_loc,
        handler: None,
    });
    f.blocks.len() - 1
}

fn remap(b: &mut Block, map: &dyn Fn(usize) -> usize) {
    let re = |t: &mut BlockId| *t = BlockId(map(t.0 as usize) as u32);
    match &mut b.term {
        Terminator::Jump(t) => re(t),
        Terminator::Branch { then, else_, .. } => {
            re(then);
            re(else_);
        }
        _ => {}
    }
    if let Some((h, _)) = &mut b.handler {
        re(h);
    }
}

/// Splits `f` into a guarded integer copy and an unchanged fallback.
fn guard(f: &mut Function, ps: &[Var]) {
    let n = f.blocks.len();

    // The fallback: blocks `n..2n`, an unchanged copy with its own variables
    // (except the parameters), so analyses of the two copies stay apart.
    let n_params = f.params.len();
    let n_vars = f.vars.len();
    let renamed: Vec<Var> = (0..n_vars)
        .map(|v| {
            if v < n_params {
                Var(v as u32)
            } else {
                let ty = f.vars[v];
                let nv = new_var(f, ty);
                if f.is_non_null(Var(v as u32)) {
                    f.set_non_null(nv);
                }
                nv
            }
        })
        .collect();
    let rename = |v: &mut Var| *v = renamed[v.0 as usize];
    for k in 0..n {
        let mut b = f.blocks[k].clone();
        for inst in &mut b.insts {
            if let Some(d) = inst.def_mut() {
                rename(d);
            }
            inst.uses_mut(rename);
        }
        b.term.uses_mut(rename);
        if let Some((_, v)) = &mut b.handler {
            rename(v);
        }
        remap(&mut b, &|t| n + t);
        f.blocks.push(b);
    }
    // The integer copy keeps blocks `1..n`; its entry moves to `2n`.
    let fast_entry = f.blocks.len();
    let entry = f.blocks[0].clone();
    f.blocks.push(entry);
    let to_fast = |t: usize| if t == 0 { fast_entry } else { t };
    for k in (1..n).chain([fast_entry]) {
        remap(&mut f.blocks[k], &to_fast);
    }

    // Guards in the entry block: each parameter converts to `i32` and back
    // unchanged, and is not `-0` (`1 / p` is `-Infinity` only for `-0`; only
    // checked when the `i32` value is 0).
    let term_loc = f.blocks[0].term_loc;
    f.blocks[0] = Block {
        insts: Vec::new(),
        locs: Vec::new(),
        term: Terminator::Unreachable,
        term_loc,
        handler: None,
    };
    let slow = BlockId(n as u32);
    let mut cur = 0;
    let mut reassign = Vec::new();
    for &p in ps {
        let t = new_var(f, MTy::I32);
        let back = new_var(f, MTy::F64);
        let ok = new_var(f, MTy::Bool);
        let zero = new_var(f, MTy::I32);
        let nz = new_var(f, MTy::Bool);
        let one = new_var(f, MTy::F64);
        let ninf = new_var(f, MTy::F64);
        let r = new_var(f, MTy::F64);
        let pos = new_var(f, MTy::Bool);
        let nz_block = new_block(f, term_loc);
        let neg_zero_block = new_block(f, term_loc);
        let next = new_block(f, term_loc);
        f.blocks[cur].insts.extend([
            Inst::Convert {
                dst: t,
                op: ConvOp::F64ToI32,
                src: p,
            },
            Inst::Convert {
                dst: back,
                op: ConvOp::I32ToF64,
                src: t,
            },
            Inst::Compare {
                dst: ok,
                op: CmpOp::Eq,
                ty: MTy::F64,
                lhs: back,
                rhs: p,
            },
        ]);
        f.blocks[cur].term = Terminator::Branch {
            cond: ok,
            then: BlockId(nz_block as u32),
            else_: slow,
        };
        f.blocks[nz_block].insts.extend([
            Inst::Const {
                dst: zero,
                value: Const::I32(0),
            },
            Inst::Compare {
                dst: nz,
                op: CmpOp::Ne,
                ty: MTy::I32,
                lhs: t,
                rhs: zero,
            },
        ]);
        f.blocks[nz_block].term = Terminator::Branch {
            cond: nz,
            then: BlockId(next as u32),
            else_: BlockId(neg_zero_block as u32),
        };
        f.blocks[neg_zero_block].insts.extend([
            Inst::Const {
                dst: one,
                value: Const::F64(1.0),
            },
            Inst::Const {
                dst: ninf,
                value: Const::F64(f64::NEG_INFINITY),
            },
            Inst::Binary {
                dst: r,
                op: BinOp::Div,
                ty: MTy::F64,
                lhs: one,
                rhs: p,
            },
            Inst::Compare {
                dst: pos,
                op: CmpOp::Ne,
                ty: MTy::F64,
                lhs: r,
                rhs: ninf,
            },
        ]);
        f.blocks[neg_zero_block].term = Terminator::Branch {
            cond: pos,
            then: BlockId(next as u32),
            else_: slow,
        };
        reassign.push(Inst::Convert {
            dst: p,
            op: ConvOp::I32ToF64,
            src: t,
        });
        cur = next;
    }
    f.blocks[cur].insts = reassign;
    f.blocks[cur].term = Terminator::Jump(BlockId(fast_entry as u32));
}
