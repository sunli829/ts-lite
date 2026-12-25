//! What a program leaves to run time, counted (`TSL_DYNAMIC=1`, a
//! diagnostic tool): the operations whose work depends on what a value turns
//! out to be, by kind and by the source line they come from.

use std::collections::HashMap;

use crate::{Inst, MTy, Program, SourceLoc};

/// What `inst` decides at run time, if anything.
fn dynamic(prog: &Program, inst: &Inst) -> Option<&'static str> {
    Some(match inst {
        Inst::DynGet { .. } => "any: property",
        Inst::DynCall { name: Some(n), .. } => match prog.strings[n.0 as usize].as_str() {
            crate::DYN_GET_NAME => "any: property by name",
            crate::DYN_SET_NAME => "any: assignment",
            crate::DYN_METHOD_NAME => "any: method by name",
            _ => "any: method",
        },
        Inst::DynCall { name: None, .. } => "any: call",
        Inst::DynIndex { .. } => "any: index",
        Inst::CheckedCast { .. } => "cast of any",
        Inst::IfaceGet { open: true, .. } | Inst::IfaceSet { open: true, .. } => {
            "open interface: field"
        }
        Inst::IfaceGet { .. } | Inst::IfaceSet { .. } => "interface: field",
        Inst::CallIface { .. } => "interface: method",
        Inst::CallVirtual { .. } => "virtual method",
        Inst::ValueEq { .. } => "equality of unions",
        Inst::BoxPrim { .. } => "boxed number or boolean",
        Inst::TypeTest { .. } => "type test",
        Inst::DictGet { .. } | Inst::DictSet { .. } | Inst::DictHas { .. } => "dictionary",
        _ => return None,
    })
}

/// By interface, the classes whose objects are used through it (its itables,
/// as indices into `Program::itables`).
type Implementers = Vec<Vec<usize>>;

fn implementers(prog: &Program) -> Implementers {
    let mut out = vec![Vec::new(); prog.n_ifaces as usize];
    for (i, t) in prog.itables.iter().enumerate() {
        out[t.iface as usize].push(i);
    }
    out
}

/// Why the access `inst` of an interface's member is not decided at compile
/// time (see `devirt`).
fn reason(prog: &Program, of: &Implementers, inst: &Inst) -> Option<String> {
    let (iface, member, call) = match *inst {
        Inst::IfaceGet { iface, member, .. } | Inst::IfaceSet { iface, member, .. } => {
            (iface, member as usize, false)
        }
        Inst::CallIface { iface, method, .. } => (iface, method as usize, true),
        _ => return None,
    };
    let tables: Vec<_> = of[iface as usize]
        .iter()
        .map(|&i| &prog.itables[i])
        .collect();
    let mut kinds: Vec<_> = if call {
        tables
            .iter()
            .filter_map(|t| t.methods.get(member))
            .map(|m| (m.0, None))
            .collect()
    } else {
        tables
            .iter()
            .filter_map(|t| t.fields.get(member))
            .map(|&(at, elem)| (at, Some(elem as u8)))
            .collect()
    };
    kinds.sort_unstable();
    kinds.dedup();
    let meta = &prog.ifaces[iface as usize];
    let accessor = call
        && meta
            .methods
            .get(member)
            .is_some_and(|m| m.name.contains('#'));
    Some(format!(
        "{}{}, {}",
        if accessor { "accessor, " } else { "" },
        if meta.open {
            "objects read by name too"
        } else {
            "only its classes"
        },
        match (tables.len(), kinds.len()) {
            (0, _) => "no class".into(),
            (1, _) => "one class".into(),
            (_, 1) => "all classes alike".into(),
            (_, n @ 2..=4) => format!("{n} implementations"),
            _ => "5 or more implementations".to_string(),
        }
    ))
}

/// The source line `loc` stands for (of an inlined instruction, its own).
fn place(prog: &Program, mut loc: SourceLoc) -> (u32, u32) {
    while let Some(i) = loc.inlined_index() {
        match prog.inline_locs.get(i) {
            Some(l) => loc = l.loc,
            None => break,
        }
    }
    (loc.file, loc.line)
}

/// How many operations, and how many come from each file and line.
type Places = (usize, HashMap<(u32, u32), usize>);

/// Prints the operations of `prog` left to run time, on stderr, when
/// `TSL_DYNAMIC` is set: how many of each kind, and the lines with the most
/// (`TSL_DYNAMIC=<text>`: only the kinds whose names contain it, more
/// lines).
pub fn report(prog: &Program) {
    let Some(want) = std::env::var_os("TSL_DYNAMIC") else {
        return;
    };
    let want = want.to_string_lossy();
    let (want, lines) = if want == "1" { ("", 6) } else { (&*want, 40) };
    let mut kinds: HashMap<&str, Places> = HashMap::new();
    let of = implementers(prog);
    let mut reasons: HashMap<(&str, String), usize> = HashMap::new();
    let mut total = 0;
    for f in &prog.funcs {
        for b in &f.blocks {
            total += b.insts.len();
            for (i, inst) in b.insts.iter().enumerate() {
                let Some(kind) = dynamic(prog, inst) else {
                    continue;
                };
                if let Some(why) = reason(prog, &of, inst) {
                    *reasons.entry((kind, why)).or_default() += 1;
                }
                let mut loc = b.locs.get(i).copied().unwrap_or_default();
                if !loc.is_valid() {
                    loc = f.source;
                }
                let e = kinds.entry(kind).or_default();
                e.0 += 1;
                *e.1.entry(place(prog, loc)).or_default() += 1;
            }
        }
    }
    let boxed = prog.funcs.iter().flat_map(|f| &f.vars);
    let refs = boxed.clone().filter(|t| **t == MTy::Ref).count();
    eprintln!(
        "dynamic: {} functions, {total} instructions, {} variables ({refs} references)",
        prog.funcs.len(),
        boxed.count()
    );
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1 .0));
    for (kind, (n, places)) in kinds.iter().filter(|k| k.0.contains(want)) {
        eprintln!("dynamic: {n} {kind}");
        let mut why: Vec<_> = reasons.iter().filter(|r| r.0 .0 == *kind).collect();
        why.sort_by_key(|r| (std::cmp::Reverse(*r.1), &r.0 .1));
        for ((_, why), n) in why {
            eprintln!("dynamic:   {n} with {why}");
        }
        let mut places: Vec<_> = places.iter().collect();
        places.sort_by_key(|p| (std::cmp::Reverse(*p.1), *p.0));
        for ((file, line), n) in places.iter().take(lines) {
            let name = prog.source_files.get(*file as usize);
            let name = name.map_or("?", |s| s.rsplit(['/', '\\']).next().unwrap_or(s));
            eprintln!("dynamic:     {n} {name}:{line}");
        }
    }
}
