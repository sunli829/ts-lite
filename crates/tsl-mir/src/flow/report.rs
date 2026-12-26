//! Why operations are left for run time (`TSL_DYNAMIC`).

use tsl_diagnostics::map::{HashMap, HashSet};

use super::{resolve::New, Flow, Origin, Source};
use crate::{Inst, Program};

/// Prints, on stderr, why the operations of each kind that [`resolve_flows`]
/// leaves are decided at run time (`TSL_DYNAMIC`, see [`crate::census`]).
pub(super) fn explain(
    prog: &Program,
    flow: &Flow,
    changes: &[(u32, u32, u32, New)],
    cuts: &HashMap<(u32, u32), u32>,
) {
    let changed: HashSet<_> = changes.iter().map(|c| (c.0, c.1, c.2)).collect();
    let mut kinds: HashMap<(&str, String), usize> = HashMap::default();
    for (i, (f, vars)) in prog.funcs.iter().zip(&flow.vars).enumerate() {
        let insts = (f.blocks.iter().enumerate())
            .flat_map(|(b, block)| block.insts.iter().enumerate().map(move |(k, i)| (b, k, i)));
        for (b, k, inst) in insts {
            let (func, b, k) = (i as u32, b as u32, k as u32);
            if changed.contains(&(func, b, k)) || cuts.get(&(func, b)).is_some_and(|end| k >= *end)
            {
                continue;
            }
            let (kind, on) = match inst {
                Inst::IfaceGet { object, .. } | Inst::IfaceSet { object, .. } => {
                    ("interface fields", *object)
                }
                Inst::CallIface { args, .. } => ("interface methods", args[0]),
                Inst::CallVirtual { args, .. } => ("virtual methods", args[0]),
                Inst::CallClosure { args, .. } => ("function values", args[0]),
                Inst::DynGet { object, .. } | Inst::DynIndex { object, .. } => {
                    ("properties of `any`", *object)
                }
                Inst::DynCall { callee, .. } => ("calls of `any`", *callee),
                // (What throws, by itself.)
                Inst::CheckedCast { .. }
                    if flow.throws(func, &f.blocks[b as usize], k as usize) =>
                {
                    continue;
                }
                Inst::CheckedCast { src, .. } => ("casts of `any`", *src),
                _ => continue,
            };
            let set = flow.sets.get(vars[on.0 as usize]);
            let sources: Vec<&str> = (Source::ALL.iter())
                .filter(|s| set.contains(&Origin::Any(s.0)))
                .map(|s| s.1)
                .collect();
            let why = match (&sources[..], &set[..]) {
                ([], []) => "no value gets there".to_string(),
                ([], [Origin::Class(k)]) if flow.may_have(*k, None) => {
                    "objects made by adding properties by name".to_string()
                }
                ([], [_]) => "one kind of value".to_string(),
                ([], all) => match all.len() {
                    n @ 2..=4 => format!("{n} kinds of values"),
                    _ => "5 or more kinds of values".to_string(),
                },
                _ => format!("unknown: {}", sources.join(", ")),
            };
            *kinds.entry((kind, why)).or_default() += 1;
        }
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_by(|a, b| (a.0 .0, b.1, &a.0 .1).cmp(&(b.0 .0, a.1, &b.0 .1)));
    for ((kind, why), n) in kinds {
        eprintln!("dynamic: flow: {n} {kind}: {why}");
    }
}
