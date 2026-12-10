//! Devirtualization of interface calls (M5.8).

use crate::{Inst, Program};

/// Turns calls of interface methods into direct calls when a single class
/// implements the interface: every value of the interface type is then an
/// instance of that class (dynamic objects cannot be converted to
/// interfaces).
pub fn devirtualize_interfaces(prog: &mut Program) {
    let mut only: Vec<Option<usize>> = vec![None; prog.n_ifaces as usize];
    let mut count = vec![0u32; prog.n_ifaces as usize];
    for (i, t) in prog.itables.iter().enumerate() {
        count[t.iface as usize] += 1;
        only[t.iface as usize] = Some(i);
    }
    for f in &mut prog.funcs {
        for block in &mut f.blocks {
            for inst in &mut block.insts {
                if let Inst::CallIface {
                    dst,
                    iface,
                    method,
                    args,
                } = inst
                {
                    let i = *iface as usize;
                    if count[i] == 1 {
                        let t = &prog.itables[only[i].expect("itable")];
                        *inst = Inst::Call {
                            dst: *dst,
                            func: t.methods[*method as usize],
                            args: std::mem::take(args),
                        };
                    }
                }
            }
        }
    }
}
