//! Host functions bound to backend primitives (`HostSig::prim`, design doc
//! 11.13 stage 2a-3).

use tsl_diagnostics::SourceMap;
use tsl_hir::{HostKind, HostSig, MathOp, Prim, Ty};
use tsl_mir::Inst;

fn host(prim: Option<Prim>, allowed: Option<Vec<String>>) -> HostSig {
    HostSig {
        module: Some("native:t".into()),
        name: "sq".into(),
        kind: HostKind::Function,
        params: vec![Ty::F64],
        ret: Ty::F64,
        allowed_importers: allowed,
        prim,
    }
}

fn compile(src: &str, hosts: &[HostSig]) -> Result<tsl_driver::Compiled, String> {
    let mut sources = SourceMap::new();
    let file = sources.add("main.ts", src);
    let mut all = hosts.to_vec();
    all.extend(tsl_driver::builtin_hosts());
    tsl_driver::compile(&mut sources, file, &all).map_err(|d| format!("{d:?}"))
}

/// The instructions of the module's init function.
fn init_insts(c: &tsl_driver::Compiled) -> Vec<&Inst> {
    let f = &c.mir.funcs[c.mir.init.0 as usize];
    f.blocks.iter().flat_map(|b| b.insts.iter()).collect()
}

const SRC: &str = r#"
import { sq } from "native:t";
let x = 2;
x = sq(x);
"#;

#[test]
fn prim_host_call_is_the_primitive() {
    let c = compile(SRC, &[host(Some(Prim::Math(MathOp::Sqrt)), None)]).unwrap();
    let insts = init_insts(&c);
    assert!(insts.iter().any(|i| matches!(
        i,
        Inst::Math {
            op: MathOp::Sqrt,
            ..
        }
    )));
    assert!(!insts
        .iter()
        .any(|i| matches!(i, Inst::CallHost { host: 0, .. })));
}

#[test]
fn plain_host_call_stays_a_host_call() {
    let c = compile(SRC, &[host(None, None)]).unwrap();
    let insts = init_insts(&c);
    assert!(insts
        .iter()
        .any(|i| matches!(i, Inst::CallHost { host: 0, .. })));
    assert!(!insts.iter().any(|i| matches!(i, Inst::Math { .. })));
}

#[test]
fn prelude_private_module_is_hidden_from_user_code() {
    let allowed = Some(vec![tsl_types::PRELUDE_IMPORTER.to_string()]);
    let Err(err) = compile(SRC, &[host(None, allowed)]) else {
        panic!("a user import of a prelude-private module must be rejected");
    };
    assert!(err.contains("private"), "{err}");
}

#[test]
fn prim_host_used_as_a_value_is_the_primitive() {
    let src = r#"
import { sq } from "native:t";
const f: (x: number) => number = sq;
let y = f(4);
"#;
    let c = compile(src, &[host(Some(Prim::Math(MathOp::Sqrt)), None)]).unwrap();
    let all: Vec<&Inst> = c
        .mir
        .funcs
        .iter()
        .flat_map(|f| f.blocks.iter().flat_map(|b| b.insts.iter()))
        .collect();
    // `sq` is host 0 (the prelude calls other hosts).
    assert!(!all
        .iter()
        .any(|i| matches!(i, Inst::CallHost { host: 0, .. })));
    assert!(all.iter().any(|i| matches!(
        i,
        Inst::Math {
            op: MathOp::Sqrt,
            ..
        }
    )));
}
