//! Functions the program cannot call: their bodies dropped before the
//! other passes (the checker creates functions it does not use in the end:
//! closures of lambdas checked once more in another context, and the
//! accessors of the object literals among them).

use crate::{Block, ClassKind, FuncId, Inst, Program, SourceLoc, Terminator, TypeDesc};

/// Gives each function no call can reach a body of one unreachable block;
/// returns how many. (Their indices stay, for those of the others.) Calls
/// start at the program's start, `roots` (those the host calls: the
/// exported ones), the functions making values read by name of a
/// property's type, and the methods (vtables and itables) of the classes
/// with objects: object literals' made by a reached function or read by
/// `JSON.parse`, the others' all.
pub fn strip_unreachable_functions(prog: &mut Program, roots: &[FuncId]) -> usize {
    let n = prog.funcs.len();
    let n_classes = prog.classes.len();
    let mut itables: Vec<Vec<usize>> = vec![Vec::new(); n_classes];
    let mut reached = vec![false; n];
    let mut live = vec![false; n_classes];
    let mut work: Vec<FuncId> = Vec::new();
    let mut classes: Vec<usize> = Vec::new();
    for (i, t) in prog.itables.iter().enumerate() {
        match itables.get_mut(t.class as usize) {
            Some(list) => list.push(i),
            // (A built-in type's.)
            None => work.extend(&t.methods),
        }
    }
    work.push(prog.init);
    work.extend(roots);
    for i in &prog.ifaces {
        let adapters = i.fields.iter().map(|f| f.adapter);
        work.extend(
            adapters
                .chain(i.methods.iter().map(|m| m.adapter))
                .flatten()
                .map(FuncId),
        );
    }
    for (c, layout) in prog.classes.iter().enumerate() {
        if layout.kind != ClassKind::ObjectLiteral {
            classes.push(c);
        }
    }
    for t in &prog.types {
        if let TypeDesc::Object { class, .. } = t {
            classes.push(*class as usize);
        }
    }
    loop {
        while let Some(c) = classes.pop() {
            if c >= n_classes || std::mem::replace(&mut live[c], true) {
                continue;
            }
            work.extend(&prog.classes[c].vtable);
            for &i in &itables[c] {
                work.extend(&prog.itables[i].methods);
            }
        }
        let Some(f) = work.pop() else {
            break;
        };
        match reached.get_mut(f.0 as usize) {
            Some(r) if !*r => *r = true,
            _ => continue,
        }
        for b in &prog.funcs[f.0 as usize].blocks {
            for inst in &b.insts {
                match inst {
                    Inst::Call { func, .. } | Inst::NewClosure { func, .. } => work.push(*func),
                    Inst::NewObject { class, .. } => classes.push(*class as usize),
                    _ => {}
                }
            }
        }
    }
    let mut stripped = 0;
    for (f, r) in prog.funcs.iter_mut().zip(&reached) {
        if *r {
            continue;
        }
        stripped += 1;
        f.vars.truncate(f.params.len());
        f.non_null.truncate(f.params.len());
        f.blocks = vec![Block {
            insts: Vec::new(),
            locs: Vec::new(),
            term: Terminator::Unreachable,
            term_loc: SourceLoc::NONE,
            handler: None,
        }];
    }
    stripped
}
