//! The host functions as TypeScript declarations.

use tsl_hir::{HostKind, HostSig};

use crate::Type;

/// A type in TypeScript declaration syntax (function types name their
/// parameters).
fn decl_type(t: Type) -> String {
    use tsl_hir::TyKind;
    let wrap = |t: Type| match t.kind() {
        TyKind::Union(_) | TyKind::Func(..) => format!("({})", decl_type(t)),
        _ => decl_type(t),
    };
    match t.kind() {
        TyKind::Func(params, ret, rest) => {
            let n = params.len();
            let ps: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let dots = if rest && i + 1 == n { "..." } else { "" };
                    format!("{dots}a{i}: {}", decl_type(*p))
                })
                .collect();
            format!("({}) => {}", ps.join(", "), decl_type(ret))
        }
        TyKind::Array(e) => format!("{}[]", wrap(e)),
        TyKind::Union(members) => {
            let mut parts: Vec<String> = members
                .iter()
                .filter(|m| !m.is_nullish())
                .map(|m| wrap(*m))
                .collect();
            for m in [Type::Null, Type::Undefined] {
                if members.contains(&m) {
                    parts.push(m.to_string());
                }
            }
            parts.join(" | ")
        }
        _ => t.to_string(),
    }
}

pub(crate) struct HostDecl<'a> {
    pub sig: &'a HostSig,
    pub param_names: &'a [String],
    pub doc: Option<&'a str>,
}

/// Renders host functions as TypeScript declarations.
pub(crate) fn declarations(decls: &[HostDecl<'_>], builtins: usize) -> String {
    use std::fmt::Write;
    let mut out = String::from("// Host functions of a ts-lite VM.\n");
    let signature = |out: &mut String, d: &HostDecl<'_>, indent: &str, prefix: &str| {
        if let Some(doc) = d.doc {
            out.push_str(indent);
            out.push_str("/**\n");
            for line in doc.lines() {
                // No trailing space on an empty line.
                let sep = if line.is_empty() { "" } else { " " };
                let _ = writeln!(out, "{indent} *{sep}{line}");
            }
            let _ = writeln!(out, "{indent} */");
        }
        // Methods do not declare the object parameter.
        let skip = matches!(d.sig.kind, HostKind::Method(_)) as usize;
        let params: Vec<String> = d.sig.params[skip..]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let name = d
                    .param_names
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("arg{i}"));
                format!("{name}: {}", decl_type(*t))
            })
            .collect();
        match d.sig.kind {
            HostKind::Constructor(_) => {
                let _ = writeln!(out, "{indent}constructor({});", params.join(", "));
            }
            HostKind::AsyncFunction => {
                let _ = writeln!(
                    out,
                    "{indent}{prefix}{}({}): Promise<{}>;",
                    d.sig.name,
                    params.join(", "),
                    decl_type(d.sig.ret)
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "{indent}{prefix}{}({}): {};",
                    d.sig.name,
                    params.join(", "),
                    decl_type(d.sig.ret)
                );
            }
        }
    };
    let is_fn =
        |d: &&HostDecl<'_>| matches!(d.sig.kind, HostKind::Function | HostKind::AsyncFunction);
    // The built-in host functions and built-in internal modules come first
    // (and are not declared in user `.d.ts`).
    let user_decls = &decls[builtins.min(decls.len())..];
    for d in user_decls
        .iter()
        .filter(is_fn)
        .filter(|d| d.sig.module.is_none())
    {
        signature(&mut out, d, "", "declare function ");
    }
    let mut modules: Vec<&str> = Vec::new();
    for d in user_decls {
        if d.sig.allowed_importers.is_some() {
            continue;
        }
        if let Some(m) = d.sig.module.as_deref() {
            if !modules.contains(&m) {
                modules.push(m);
            }
        }
    }
    for m in modules {
        let _ = writeln!(out, "\ndeclare module {m:?} {{");
        for (i, d) in decls.iter().enumerate().skip(builtins) {
            if d.sig.module.as_deref() != Some(m) {
                continue;
            }
            match d.sig.kind {
                HostKind::Function | HostKind::AsyncFunction => {
                    signature(&mut out, d, "  ", "export function ")
                }
                HostKind::Class => {
                    let _ = writeln!(out, "  export class {} {{", d.sig.name);
                    for member in decls.iter().filter(|e| {
                        matches!(e.sig.kind,
                            HostKind::Constructor(c) | HostKind::Method(c) if c as usize == i)
                    }) {
                        signature(&mut out, member, "    ", "");
                    }
                    out.push_str("  }\n");
                }
                _ => {}
            }
        }
        out.push_str("}\n");
    }
    out
}
